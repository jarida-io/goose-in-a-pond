//! Speech outside a turn, like a reminder: it queues for the audio bus like every other sound,
//! yields to the person, and picks up again where it was cut off.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use pond_core::models::ports::voice_output::VoiceOutput;
use pond_voice::text::{split_text, SpeechUnit};
use tokio::task::JoinHandle;

use crate::{bus, Claim, Floor};

/// The longest an announcement queues for the speaker before it is dropped.
const WAITS_AT_MOST: Duration = Duration::from_secs(300);

/// How often an announcement still being made checks whether the bus is wanted back.
const RECHECK: Duration = Duration::from_millis(25);

type Player = Arc<dyn Fn(&Floor, Vec<u8>) -> Result<()> + Send + Sync>;

enum Heard {
    All,
    /// The bus was wanted back before this unit had been heard to its end.
    CutIn(usize),
    /// The voice plays (or prints) its words itself, so they never reach the bus.
    Unsynthesisable,
}

enum Part {
    Unmade,
    Making(JoinHandle<Result<Option<Vec<u8>>>>),
    Made(Option<Vec<u8>>),
}

/// The units of one announcement. What is made stays until it has been heard, so a cut unit is
/// not made again.
struct Reel {
    voice: Arc<dyn VoiceOutput>,
    units: Vec<SpeechUnit>,
    parts: Vec<Part>,
}

impl Reel {
    fn new(voice: Arc<dyn VoiceOutput>, text: &str) -> Self {
        let units = split_text(text);
        let parts = units.iter().map(|_| Part::Unmade).collect();
        Self {
            voice,
            units,
            parts,
        }
    }

    fn start(&mut self, k: usize) {
        if let Some(part @ Part::Unmade) = self.parts.get_mut(k) {
            let (voice, unit) = (self.voice.clone(), self.units[k].clone());
            *part = Part::Making(tokio::spawn(
                async move { voice.synthesize_unit(&unit).await },
            ));
        }
    }

    /// Unit `k`'s audio, `None` from a voice that makes none. Dropping the wait loses nothing.
    async fn made(&mut self, k: usize) -> Result<Option<Vec<u8>>> {
        self.start(k);
        if let Part::Making(making) = &mut self.parts[k] {
            let wav = making.await.context("making an announcement panicked")??;
            self.parts[k] = Part::Made(wav);
        }
        match &self.parts[k] {
            Part::Made(wav) => Ok(wav.clone()),
            _ => Ok(None),
        }
    }

    fn heard(&mut self, k: usize) {
        self.parts[k] = Part::Unmade;
    }
}

/// Says text on the voice once it holds the audio bus: behind any turn in the queue, never over
/// one, and from the cut unit again after a turn or a ping took the bus from it.
#[derive(Clone)]
pub struct Announcer {
    voice: Arc<dyn VoiceOutput>,
}

impl Announcer {
    pub fn new(voice: Arc<dyn VoiceOutput>) -> Self {
        Self { voice }
    }

    /// Returns once the text has been said, or failed to be.
    pub async fn speak_text(&self, text: &str) -> Result<()> {
        self.say(Claim::Notice, text, on_the_bus()).await
    }

    /// The same for a text that takes minutes: whatever else has something to say goes first.
    pub async fn read_text(&self, text: &str) -> Result<()> {
        self.say(Claim::Reading, text, on_the_bus()).await
    }

    async fn say(&self, claim: Claim, text: &str, play: Player) -> Result<()> {
        let mut reel = Reel::new(self.voice.clone(), text);
        let mut from = 0;
        while from < reel.units.len() {
            let floor = tokio::task::spawn_blocking(move || {
                bus().claim(claim, Some(WAITS_AT_MOST), || true)
            })
            .await
            .context("the announcement's claim panicked")?
            .ok_or_else(|| anyhow!("the speaker stayed busy"))?;
            match play_units(&mut reel, from, floor, &play).await? {
                Heard::All => break,
                Heard::CutIn(unit) => {
                    from = unit;
                    tracing::info!(
                        kind = "announcement_resumes",
                        from,
                        "an announcement gave the speaker up and will pick up again"
                    );
                }
                Heard::Unsynthesisable => return self.voice.speak(text).await,
            }
        }
        Ok(())
    }
}

fn on_the_bus() -> Player {
    Arc::new(|floor: &Floor, wav| floor.play_wav(wav))
}

/// Plays what is left on `floor`, making each unit while the one before it plays: a long text made
/// whole first would hold the speaker silent for minutes.
async fn play_units(reel: &mut Reel, from: usize, floor: Floor, play: &Player) -> Result<Heard> {
    let floor = Arc::new(floor);
    for k in from..reel.units.len() {
        let wav = loop {
            if !floor.keep() {
                return Ok(Heard::CutIn(k));
            }
            if let Ok(made) = tokio::time::timeout(RECHECK, reel.made(k)).await {
                break made?;
            }
        };
        let Some(wav) = wav else {
            if k == 0 {
                return Ok(Heard::Unsynthesisable);
            }
            bail!("the voice stopped synthesising mid-announcement");
        };
        if !floor.keep() {
            return Ok(Heard::CutIn(k));
        }
        reel.start(k + 1);
        crate::tap::report_spoken(&reel.units[k].text);
        let (held, play) = (floor.clone(), play.clone());
        tokio::task::spawn_blocking(move || play(&held, wav))
            .await
            .context("an announcement's playback panicked")??;
        if !floor.keep() {
            return Ok(Heard::CutIn(k));
        }
        reel.heard(k);
    }
    Ok(Heard::All)
}

#[async_trait::async_trait]
impl pond_core::models::ports::announce::Announce for Announcer {
    async fn announce(&self, text: &str) -> Result<()> {
        self.speak_text(text).await
    }

    async fn read_out(&self, text: &str) -> Result<()> {
        self.read_text(text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// These share the process's one bus, where one test's turn would preempt another's notice.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Synthesises each unit as a WAV whose sample rate is its length, so a player can tell them
    /// apart.
    #[derive(Default)]
    struct Synth(AtomicUsize);

    #[async_trait]
    impl VoiceOutput for Synth {
        async fn speak(&self, _text: &str) -> Result<()> {
            unreachable!("an announcement synthesises and plays on the bus itself")
        }

        async fn synthesize(&self, text: &str) -> Result<Option<Vec<u8>>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Some(pond_voice::dsp::encode_wav_pcm16(
                &[],
                8_000 + text.len() as u32,
            )))
        }
    }

    /// A sentence long enough that two of them do not fit one unit.
    fn long_sentence(start: &str) -> String {
        format!("{start} is ready {}now. ", "and waiting ".repeat(9))
    }

    fn rate(wav: &[u8]) -> u32 {
        u32::from_le_bytes(wav[24..28].try_into().unwrap())
    }

    fn recording(played: Arc<Mutex<Vec<u32>>>) -> Player {
        Arc::new(move |floor: &Floor, wav| {
            assert!(floor.keep(), "played only while holding the bus");
            played.lock().unwrap().push(rate(&wav));
            Ok(())
        })
    }

    #[tokio::test]
    async fn every_unit_is_synthesised_and_played_while_holding_the_bus() {
        let _one = ONE_AT_A_TIME.lock().await;
        let voice = Arc::new(Synth::default());
        let played = Arc::new(Mutex::new(Vec::new()));
        let text = long_sentence("First").repeat(3);
        Announcer::new(voice.clone())
            .say(Claim::Notice, &text, recording(played.clone()))
            .await
            .unwrap();
        assert!(voice.0.load(Ordering::SeqCst) >= 2);
        assert_eq!(voice.0.load(Ordering::SeqCst), played.lock().unwrap().len());
    }

    #[tokio::test]
    async fn an_announcement_queues_behind_a_turn() {
        let _one = ONE_AT_A_TIME.lock().await;
        let turn = tokio::task::spawn_blocking(|| bus().claim(Claim::Turn, None, || true))
            .await
            .unwrap()
            .unwrap();
        let played = Arc::new(Mutex::new(Vec::new()));
        let announcing = tokio::spawn({
            let played = played.clone();
            async move {
                Announcer::new(Arc::new(Synth::default()))
                    .say(Claim::Notice, "Your timer is done.", recording(played))
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(played.lock().unwrap().is_empty(), "not over the turn");
        drop(turn);
        announcing.await.unwrap().unwrap();
        assert_eq!(played.lock().unwrap().len(), 1);
    }

    /// A turn arrives during the second unit: the announcement yields, waits for the turn, and
    /// says the second unit again before the third.
    #[tokio::test]
    async fn a_cut_announcement_picks_up_at_the_unit_it_was_cut_in() {
        let _one = ONE_AT_A_TIME.lock().await;
        let played = Arc::new(Mutex::new(Vec::new()));
        let plays = Arc::new(AtomicUsize::new(0));
        let player: Player = Arc::new({
            let played = played.clone();
            move |floor: &Floor, wav| {
                played.lock().unwrap().push(rate(&wav));
                if plays.fetch_add(1, Ordering::SeqCst) == 1 {
                    std::thread::spawn(|| {
                        let turn = bus().claim(Claim::Turn, None, || true);
                        std::thread::sleep(Duration::from_millis(30));
                        drop(turn);
                    });
                    while floor.keep() {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                Ok(())
            }
        });
        let voice = Arc::new(Synth::default());
        let text = ["The tea", "A second thing", "Something else again"].map(long_sentence);
        Announcer::new(voice.clone())
            .say(Claim::Notice, &text.concat(), player)
            .await
            .unwrap();
        let played = played.lock().unwrap().clone();
        assert_eq!(played.len(), 4, "{played:?}");
        assert_eq!(played[1], played[2], "the cut unit is said again");
        assert_ne!(played[2], played[3]);
        assert_eq!(
            voice.0.load(Ordering::SeqCst),
            3,
            "and is not synthesised again"
        );
    }

    /// Never finishes a unit until it is let go.
    struct Slow(Arc<tokio::sync::Semaphore>);

    #[async_trait]
    impl VoiceOutput for Slow {
        async fn speak(&self, _text: &str) -> Result<()> {
            unreachable!("an announcement synthesises and plays on the bus itself")
        }

        async fn synthesize(&self, text: &str) -> Result<Option<Vec<u8>>> {
            self.0.acquire().await?.forget();
            Synth::default().synthesize(text).await
        }
    }

    #[tokio::test]
    async fn a_long_text_starts_before_the_rest_of_it_is_made() {
        let _one = ONE_AT_A_TIME.lock().await;
        let voice = Arc::new(Synth::default());
        let made_at_first_sound = Arc::new(Mutex::new(None));
        let player: Player = Arc::new({
            let (voice, first) = (voice.clone(), made_at_first_sound.clone());
            move |_: &Floor, _| {
                let made = voice.0.load(Ordering::SeqCst);
                first.lock().unwrap().get_or_insert(made);
                Ok(())
            }
        });
        let text = long_sentence("Part").repeat(12);
        Announcer::new(voice.clone())
            .say(Claim::Reading, &text, player)
            .await
            .unwrap();
        assert!(voice.0.load(Ordering::SeqCst) >= 4);
        let first = made_at_first_sound.lock().unwrap().unwrap();
        assert!(first <= 2, "{first} units were made before the first sound");
    }

    #[tokio::test]
    async fn a_turn_gets_the_speaker_while_an_announcement_is_still_being_made() {
        let _one = ONE_AT_A_TIME.lock().await;
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let played = Arc::new(Mutex::new(Vec::new()));
        let announcing = tokio::spawn({
            let (voice, played) = (Arc::new(Slow(gate.clone())), played.clone());
            async move {
                Announcer::new(voice)
                    .say(Claim::Notice, "Your timer is done.", recording(played))
                    .await
            }
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let turn = tokio::task::spawn_blocking(|| {
            bus().claim(Claim::Turn, Some(Duration::from_secs(2)), || true)
        })
        .await
        .unwrap();
        assert!(turn.is_some(), "the turn waited for the synthesis");
        drop(turn);
        gate.add_permits(1);
        announcing.await.unwrap().unwrap();
        assert_eq!(played.lock().unwrap().len(), 1, "made once, said after");
    }

    #[tokio::test]
    async fn what_an_announcement_says_reaches_the_spoken_tap() {
        let _one = ONE_AT_A_TIME.lock().await;
        // The only test that sets the spoken tap, so it needs no lock.
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        crate::set_spoken_tap(Some({
            let said = said.clone();
            Arc::new(move |text: &str| said.lock().unwrap().push(text.to_string()))
        }));
        Announcer::new(Arc::new(Synth::default()))
            .say(
                Claim::Notice,
                "Your timer is done. The tea is ready.",
                recording(Arc::new(Mutex::new(Vec::new()))),
            )
            .await
            .unwrap();
        crate::set_spoken_tap(None);
        let said = said.lock().unwrap().join(" ");
        assert!(
            said.contains("Your timer is done") && said.contains("The tea is ready"),
            "{said}"
        );
    }
}
