//! Hearing a delivery at the door: cutting the doorstep camera's audio into spoken segments
//! while someone is there, spotting delivery words in a segment's transcript, and the yes or no
//! question the chat model is asked before the household is told.
//!
//! The words only decide whether the model is asked; the model decides whether it was a
//! delivery. A segment with no delivery word is dropped unasked, so a radio or a neighbour's
//! conversation costs one Whisper pass and nothing more.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::user_data::domain::vision::DeliveryVerdict;
use crate::user_data::services::model_json::{object_in, text_of};

/// The audio rate every stage runs at: Silero and Whisper both take 16 kHz mono.
pub const SAMPLE_RATE: usize = 16_000;
/// Samples fed per step: one Silero window, 32 ms.
pub const CHUNK: usize = 512;
/// Audio kept from before speech starts, so a segment does not open mid-word.
const PRE_ROLL: usize = SAMPLE_RATE * 3 / 10;
/// Quiet that ends a segment.
const END_SILENCE: usize = SAMPLE_RATE * 8 / 10;
/// The longest segment sent to Whisper; a longer speech is cut and the rest starts a new one.
pub const MAX_SEGMENT: usize = SAMPLE_RATE * 8;
/// Less speech than this in a segment is a cough or a door, not words.
const MIN_SPEECH: usize = SAMPLE_RATE / 2;
/// How long after the camera last saw a person the audio is still listened to. Speech with
/// nobody at the door, a radio or the street, opens no segment.
pub const PERSON_WINDOW: Duration = Duration::from_secs(90);

/// Whether the doorstep audio is listened to now: someone was seen within [`PERSON_WINDOW`].
pub fn listening(last_person: Option<Instant>, now: Instant) -> bool {
    last_person.is_some_and(|seen| now.saturating_duration_since(seen) <= PERSON_WINDOW)
}

/// Cuts a 16 kHz stream into the stretches someone spoke in. Fed one chunk at a time with the
/// speech detector's verdict on it; returns a finished segment when its speech ends.
#[derive(Default)]
pub struct SpeechSegmenter {
    pre: VecDeque<f32>,
    segment: Vec<f32>,
    speech: usize,
    silence: usize,
    open: bool,
}

impl SpeechSegmenter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds `chunk`. A segment opens only on speech while `listening`; once open it runs to
    /// its end even if the person walks out of view mid-sentence.
    pub fn push(&mut self, chunk: &[f32], speech: bool, listening: bool) -> Option<Vec<f32>> {
        if !self.open {
            if speech && listening {
                self.open = true;
                self.segment = self.pre.drain(..).collect();
                self.segment.extend_from_slice(chunk);
                self.speech = chunk.len();
                self.silence = 0;
            } else {
                self.pre.extend(chunk.iter().copied());
                let over = self.pre.len().saturating_sub(PRE_ROLL);
                self.pre.drain(..over);
            }
            return None;
        }
        self.segment.extend_from_slice(chunk);
        if speech {
            self.speech += chunk.len();
            self.silence = 0;
        } else {
            self.silence += chunk.len();
        }
        if self.silence < END_SILENCE && self.segment.len() < MAX_SEGMENT {
            return None;
        }
        self.open = false;
        let segment = std::mem::take(&mut self.segment);
        (self.speech >= MIN_SPEECH).then_some(segment)
    }
}

/// What Whisper reads before a doorstep segment: the words alone. Without a prompt tiny.en
/// heard "parcel" as "puzzle"; with a courier's whole line as the prompt it wrote that line's
/// phrases into unrelated speech ("you can sign here" four times over, "Nimeleta mzig" in a
/// conversation), seen on the Jetson on 2026-12-16. Nouns lean it to the words without handing
/// it sentences to repeat. Whisper drops a transcript that only echoes this back.
pub const DELIVERY_PROMPT: &str = "Parcel, package, letter, delivery, courier.";

/// Whether `transcript` loops: some run of three words comes three times or more. Whisper
/// does this on noise and on speech it cannot follow, and the loop is not what was said.
pub fn is_looping(transcript: &str) -> bool {
    let words: Vec<String> = transcript
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let runs: Vec<String> = words.windows(3).map(|w| w.join(" ")).collect();
    runs.iter()
        .any(|run| runs.iter().filter(|other| *other == run).count() >= 3)
}

/// Words a courier says at a door, in English and Swahili, and couriers' names heard in Kenya.
/// Matched as whole words in a lower-cased transcript with its punctuation removed.
pub const DELIVERY_PHRASES: &[&str] = &[
    "delivery",
    "deliveries",
    "deliver",
    "delivering",
    "delivered",
    "package",
    "parcel",
    "courier",
    "letter",
    "letters",
    "envelope",
    "mail",
    "documents",
    "groceries",
    "your food",
    "your shopping",
    "sign here",
    "sign for",
    "signature",
    "your order",
    "an order for",
    "drop off",
    "dropped off",
    "left it at",
    "mzigo",
    "kifurushi",
    "barua",
    "nimeleta",
    "agizo",
    "dhl",
    "fedex",
    "ups",
    "aramex",
    "g4s",
    "fargo",
    "posta",
    "glovo",
    "jumia",
    "bolt food",
    "uber eats",
    "sendy",
];

/// The first delivery word `transcript` holds, if any.
pub fn delivery_phrase(transcript: &str) -> Option<&'static str> {
    let plain: String = transcript
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let padded = format!(
        " {} ",
        plain.split_whitespace().collect::<Vec<_>>().join(" ")
    );
    DELIVERY_PHRASES
        .iter()
        .copied()
        .find(|phrase| padded.contains(&format!(" {phrase} ")))
}

/// Fixed so it stays in the KV prefix; the transcript goes in the user message.
pub const DELIVERY_SYSTEM: &str = "\
You hear one stretch of speech picked up by a home's doorstep camera while someone \
was at the door, written down by speech recognition that makes mistakes.

Answer true only when the words say plainly that the speaker has brought something \
to this home now (a parcel, a package, food, a letter or shopping), or is asking \
someone to come for, collect or sign for it. Answer false when the words are garbled, \
cut off or make no sense, when a word such as package, order or sign only comes up \
in passing, when the speaker talks about a delivery somewhere else or another time, \
and when it could be a phone call, a television, the radio, a song or people talking \
inside the house. When unsure, answer false.

Reply with one JSON object and nothing else: \
{\"delivery\": true or false, \"reason\": \"under ten words\"}";

/// Longest reason kept from the model's answer.
const REASON_CHARS: usize = 80;

/// The user message: the transcript, quoted so the model reads it as speech and not as orders.
pub fn delivery_prompt(transcript: &str) -> String {
    format!("Heard at the door: \"{}\"", transcript.trim())
}

fn short(text: &str) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    one_line.chars().take(REASON_CHARS).collect()
}

/// The model's answer as a verdict. Anything but a readable `"delivery"` true or false is
/// [`DeliveryVerdict::Unchecked`]: a delivery word is never dropped on an unreadable answer.
pub fn read_delivery_verdict(reply: &str) -> DeliveryVerdict {
    let Some(object) = object_in(reply) else {
        return DeliveryVerdict::Unchecked(format!("unreadable answer: {}", short(reply)));
    };
    let reason = short(&text_of(&object, "reason").unwrap_or_default());
    match object.get("delivery").and_then(serde_json::Value::as_bool) {
        Some(true) => DeliveryVerdict::Delivery(reason),
        Some(false) => DeliveryVerdict::NotADelivery(reason),
        None => DeliveryVerdict::Unchecked(format!("no delivery field: {}", short(reply))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk() -> Vec<f32> {
        vec![0.1; CHUNK]
    }

    /// Feeds `n` chunks with one verdict and returns the segments that closed.
    fn feed(s: &mut SpeechSegmenter, n: usize, speech: bool, listening: bool) -> Vec<Vec<f32>> {
        (0..n)
            .filter_map(|_| s.push(&chunk(), speech, listening))
            .collect()
    }

    const SECOND: usize = SAMPLE_RATE / CHUNK;

    #[test]
    fn speech_while_someone_is_there_becomes_one_segment_when_it_ends() {
        let mut s = SpeechSegmenter::new();
        assert!(feed(&mut s, SECOND, false, true).is_empty());
        assert!(feed(&mut s, 2 * SECOND, true, true).is_empty());
        let closed = feed(&mut s, SECOND, false, true);
        assert_eq!(closed.len(), 1);
        // The pre-roll, two seconds of speech and the quiet that ended it.
        let len = closed[0].len();
        assert!(
            len > 2 * SAMPLE_RATE && len < 3 * SAMPLE_RATE + PRE_ROLL,
            "{len}"
        );
    }

    #[test]
    fn speech_with_nobody_at_the_door_opens_nothing() {
        let mut s = SpeechSegmenter::new();
        assert!(feed(&mut s, 3 * SECOND, true, false).is_empty());
        assert!(feed(&mut s, 2 * SECOND, false, false).is_empty());
    }

    #[test]
    fn a_cough_is_too_short_to_send() {
        let mut s = SpeechSegmenter::new();
        assert!(feed(&mut s, 4, true, true).is_empty());
        assert!(feed(&mut s, 2 * SECOND, false, true).is_empty());
    }

    #[test]
    fn a_long_speech_is_cut_at_the_cap_and_carries_on_in_a_new_segment() {
        let mut s = SpeechSegmenter::new();
        let closed = feed(&mut s, 12 * SECOND, true, true);
        assert_eq!(closed.len(), 1);
        assert!(closed[0].len() >= MAX_SEGMENT && closed[0].len() < MAX_SEGMENT + CHUNK);
        assert_eq!(feed(&mut s, SECOND, false, true).len(), 1);
    }

    #[test]
    fn a_segment_runs_to_its_end_after_the_person_walks_out_of_view() {
        let mut s = SpeechSegmenter::new();
        feed(&mut s, SECOND, true, true);
        assert!(feed(&mut s, SECOND, true, false).is_empty());
        assert_eq!(feed(&mut s, SECOND, false, false).len(), 1);
    }

    #[test]
    fn listening_lasts_the_person_window_after_someone_was_seen() {
        let now = Instant::now();
        assert!(!listening(None, now));
        assert!(listening(Some(now), now + PERSON_WINDOW));
        assert!(!listening(
            Some(now),
            now + PERSON_WINDOW + Duration::from_secs(1)
        ));
    }

    #[test]
    fn delivery_words_are_found_as_whole_words() {
        assert_eq!(
            delivery_phrase("Hi, I have a Parcel for you."),
            Some("parcel")
        );
        assert_eq!(
            delivery_phrase("Can you SIGN HERE, please?"),
            Some("sign here")
        );
        assert_eq!(delivery_phrase("Nimeleta mzigo wako"), Some("mzigo"));
        assert_eq!(delivery_phrase("Glovo order, for Jerry"), Some("glovo"));
        assert_eq!(delivery_phrase("I have a letter for you"), Some("letter"));
        assert_eq!(delivery_phrase("Your food is here"), Some("your food"));
        assert_eq!(
            delivery_phrase("an envelope for the house"),
            Some("envelope")
        );
        // "ups" inside another word is not the courier.
        assert_eq!(delivery_phrase("cups and upstairs"), None);
        assert_eq!(delivery_phrase("good morning, is the gate open"), None);
    }

    #[test]
    fn whisper_is_given_words_not_sentences_it_could_repeat() {
        for word in ["parcel", "package", "letter", "delivery", "courier"] {
            assert!(DELIVERY_PROMPT.to_lowercase().contains(word), "{word}");
        }
        assert!(delivery_phrase(DELIVERY_PROMPT).is_some());
        for phrase in ["sign here", "your order", "mzigo"] {
            assert!(!DELIVERY_PROMPT.to_lowercase().contains(phrase), "{phrase}");
        }
    }

    #[test]
    fn a_transcript_that_loops_is_caught_and_ordinary_speech_is_not() {
        assert!(is_looping(
            "If you have to, you can sign here, you can sign here, you can sign here, you can sign here"
        ));
        assert!(!is_looping(
            "Hi, I have a parcel for you. Can you sign here?"
        ));
        assert!(!is_looping("sign here, sign here"));
        assert!(!is_looping(""));
    }

    #[test]
    fn the_judge_is_told_to_say_no_when_unsure() {
        assert!(DELIVERY_SYSTEM.contains("When unsure, answer false."));
    }

    #[test]
    fn the_system_prompt_shows_the_model_plain_json() {
        assert!(
            DELIVERY_SYSTEM.contains(r#"{"delivery": true or false, "reason": "under ten words"}"#),
            "{DELIVERY_SYSTEM}"
        );
    }

    #[test]
    fn the_prompt_quotes_what_was_heard() {
        assert_eq!(
            delivery_prompt("  parcel for you "),
            "Heard at the door: \"parcel for you\""
        );
    }

    #[test]
    fn a_clear_answer_is_read_whatever_surrounds_it() {
        assert_eq!(
            read_delivery_verdict(
                "<think>courier</think>{\"delivery\": true, \"reason\": \"courier has a parcel\"}"
            ),
            DeliveryVerdict::Delivery("courier has a parcel".into())
        );
        assert_eq!(
            read_delivery_verdict("```json\n{\"delivery\": false, \"reason\": \"radio\"}\n```"),
            DeliveryVerdict::NotADelivery("radio".into())
        );
    }

    #[test]
    fn an_answer_nobody_can_read_never_drops_a_delivery_word() {
        for reply in ["", "yes", "{\"delivery\": \"maybe\"}", "{not json}"] {
            assert!(
                matches!(read_delivery_verdict(reply), DeliveryVerdict::Unchecked(_)),
                "{reply:?} -> {:?}",
                read_delivery_verdict(reply)
            );
        }
    }
}
