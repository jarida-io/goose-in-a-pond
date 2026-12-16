//! The doorstep camera's ear: listens to the camera's audio for someone at the door saying they
//! have a delivery, and records a `delivery_speech` camera event when the chat model agrees.
//!
//! Off unless `vision_listen_for_deliveries` is on, with vision and camera consent. The audio is
//! read from ffmpeg as 16 kHz mono and held only in memory: a speech detector marks where
//! someone speaks, and only while the camera has seen a person in the last
//! [`PERSON_WINDOW`](pond_core::user_data::services::delivery_speech::PERSON_WINDOW) is a segment
//! cut and written down. A transcript without a delivery word is dropped unasked; one with a
//! word goes to the model, and one event is recorded per visit.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use chrono::Utc;
use futures::StreamExt;
use pond_core::shared::ports::event_bus::{BusEvent, EventBus};
use pond_core::user_data::domain::sensor::CameraEvent;
use pond_core::user_data::domain::settings::Settings;
use pond_core::user_data::domain::vision::{self as vision_policy, DeliveryVerdict, EventSignals};
use pond_core::user_data::ports::camera_storage::CameraStorage;
use pond_core::user_data::ports::settings::SettingsRepository;
use pond_core::user_data::ports::vision::{DeliverySpeechJudge, SpeechTranscriber};
use pond_core::user_data::services::delivery_speech::{
    delivery_phrase, listening, SpeechSegmenter, CHUNK, PERSON_WINDOW, SAMPLE_RATE,
};
use pond_voice::dsp::SpeechDetector;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

use crate::ffmpeg_source::resolve_ffmpeg_bin;
use crate::live_feed::LiveCameraRegistry;
use crate::process::CaptureProcess;

/// How often the settings are read for a change of switch or address.
const SETTINGS_POLL: Duration = Duration::from_secs(5);
/// The wait before reopening an audio stream that ended or failed.
const RECONNECT_AFTER: Duration = Duration::from_secs(10);

/// Makes a fresh speech detector for each stream; `None` when none can be loaded.
pub type DetectorFactory = Arc<dyn Fn() -> Option<Box<dyn SpeechDetector + Send>> + Send + Sync>;

/// Where the doorstep audio comes from, when listening is on; `None` keeps the ear off.
pub fn audio_source(s: &Settings) -> Option<String> {
    if !(s.vision_enabled && s.cameras_enabled && s.vision_listen_for_deliveries) {
        return None;
    }
    [&s.vision_audio_url, &s.vision_camera_url]
        .into_iter()
        .map(|url| url.trim())
        .find(|url| !url.is_empty())
        .map(str::to_string)
}

/// ffmpeg argv that turns `input`'s audio into 16 kHz mono signed 16-bit samples on stdout.
fn audio_args(input: &str) -> Result<Vec<String>> {
    if input.starts_with('-') {
        bail!("the audio source must be a URL or device path, not an option");
    }
    let mut args: Vec<String> = vec!["-nostdin".into(), "-loglevel".into(), "error".into()];
    if input.starts_with("rtsp://") {
        args.extend(["-rtsp_transport".into(), "tcp".into()]);
    } else if !input.contains("://") {
        // A recorded clip plays at its own speed, as the picture's does.
        args.push("-re".into());
    }
    args.extend(["-i".into(), input.to_string()]);
    args.extend(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"].map(String::from));
    Ok(args)
}

/// What the ear needs besides the audio.
#[derive(Clone)]
pub struct EarParts {
    pub storage: Arc<dyn CameraStorage>,
    pub bus: Arc<dyn EventBus>,
    pub registry: LiveCameraRegistry,
    pub transcriber: Arc<dyn SpeechTranscriber>,
    pub judge: Arc<dyn DeliverySpeechJudge>,
}

/// What became of one spoken segment.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    /// Whisper wrote nothing down, or failed.
    Nothing,
    /// No delivery word in what was said.
    NoDeliveryWord,
    /// A delivery word, and the model said it was not a delivery here.
    NotADelivery,
    /// A delivery was already announced in this visit.
    AlreadyAnnounced,
    /// Recorded as a `delivery_speech` event.
    Announced { confirmed: bool },
    /// The household's event types leave this kind out, or the event could not be stored.
    NotRecorded,
}

/// Writes one segment down, asks about it, and records the event. `announced` is when this
/// camera last announced a delivery, so one visit raises one event.
pub async fn hear(
    parts: &EarParts,
    camera_id: &str,
    segment: &[f32],
    announced: &Mutex<Option<Instant>>,
) -> Heard {
    let seconds = segment.len() as f32 / SAMPLE_RATE as f32;
    let transcript = match parts.transcriber.transcribe(segment).await {
        Ok(text) if !text.trim().is_empty() => text.trim().to_string(),
        Ok(_) => {
            tracing::info!(camera = %camera_id, seconds, "doorstep speech wrote down as nothing");
            return Heard::Nothing;
        }
        Err(e) => {
            tracing::warn!(camera = %camera_id, error = %format!("{e:#}"), "doorstep speech could not be written down");
            return Heard::Nothing;
        }
    };
    // The words stay out of the log: they are a passer-by's speech.
    let Some(phrase) = delivery_phrase(&transcript) else {
        tracing::info!(
            target: "giap::trace",
            kind = "doorstep_speech",
            camera = %camera_id,
            seconds,
            outcome = "no_delivery_word",
            "doorstep speech held no delivery word"
        );
        return Heard::NoDeliveryWord;
    };
    if announced
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|at| at.elapsed() <= PERSON_WINDOW)
    {
        tracing::info!(camera = %camera_id, phrase, "a delivery was already announced in this visit");
        return Heard::AlreadyAnnounced;
    }
    let verdict = parts.judge.judge(&transcript).await;
    tracing::info!(
        target: "giap::trace",
        kind = "delivery_judged",
        camera = %camera_id,
        phrase,
        verdict = ?verdict,
        "the chat model judged delivery words heard at the door"
    );
    let (confirmed, reason) = match verdict {
        DeliveryVerdict::NotADelivery(_) => return Heard::NotADelivery,
        DeliveryVerdict::Delivery(reason) => (true, reason),
        DeliveryVerdict::Unchecked(reason) => (false, reason),
    };
    if !parts.registry.bus_config().passes(EventSignals {
        event_type: "delivery_speech",
        face_detected: false,
        face_recognized: false,
        face_unknown: false,
    }) {
        return Heard::NotRecorded;
    }
    let mut event = CameraEvent {
        id: None,
        camera_id: camera_id.to_string(),
        event_type: "delivery_speech".into(),
        confidence: None,
        snapshot_path: None,
        metadata: Some(
            serde_json::json!({
                "source": "doorstep_audio",
                "phrase": phrase,
                "transcript": transcript,
                "confirmed": confirmed,
                "judge_reason": reason,
            })
            .to_string(),
        ),
        acknowledged: false,
        created_at: Utc::now(),
    };
    match parts.storage.record_event(event.clone()).await {
        Ok(id) => {
            event.id = Some(id);
            *announced.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            tracing::info!(camera = %camera_id, phrase, confirmed, "delivery heard at the door");
            parts.registry.publish_event(event.clone());
            parts.bus.publish(BusEvent::Camera(event));
            Heard::Announced { confirmed }
        }
        Err(e) => {
            tracing::warn!(camera = %camera_id, error = %e, "failed to persist a delivery_speech event");
            Heard::NotRecorded
        }
    }
}

/// Reads 16 kHz s16le samples from `audio` until it ends, cutting spoken segments while
/// `last_person` is recent and handing them to `segments`. A segment that arrives while the
/// last one is still being written down is dropped, so a slow model never stalls the stream.
pub async fn listen(
    mut audio: impl AsyncRead + Unpin,
    mut detector: Box<dyn SpeechDetector + Send>,
    last_person: &Mutex<Option<Instant>>,
    segments: &mpsc::Sender<Vec<f32>>,
) -> Result<()> {
    let mut segmenter = SpeechSegmenter::new();
    let mut bytes = vec![0u8; CHUNK * 2];
    let mut chunk = vec![0f32; CHUNK];
    loop {
        if let Err(e) = audio.read_exact(&mut bytes).await {
            return match e.kind() {
                std::io::ErrorKind::UnexpectedEof => Ok(()),
                _ => Err(e.into()),
            };
        }
        for (sample, pair) in chunk.iter_mut().zip(bytes.chunks_exact(2)) {
            *sample = f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0;
        }
        let speech = detector.is_speech(&chunk);
        let hearing = listening(
            *last_person.lock().unwrap_or_else(|e| e.into_inner()),
            Instant::now(),
        );
        if let Some(segment) = segmenter.push(&chunk, speech, hearing) {
            if segments.try_send(segment).is_err() {
                tracing::info!(
                    "a doorstep segment was dropped: the last one is still being written down"
                );
            }
        }
    }
}

/// Follows the settings and runs the ear while listening is on.
pub struct DoorstepEar {
    settings: Arc<dyn SettingsRepository>,
    parts: EarParts,
    detector: DetectorFactory,
}

impl DoorstepEar {
    pub fn new(
        settings: Arc<dyn SettingsRepository>,
        parts: EarParts,
        detector: DetectorFactory,
    ) -> Self {
        Self {
            settings,
            parts,
            detector,
        }
    }

    /// Runs for the life of the server.
    pub async fn run(self) {
        let last_person: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        tokio::spawn(follow_people(self.parts.bus.clone(), last_person.clone()));
        let announced = Arc::new(Mutex::new(None));
        let mut running: Option<(String, String, tokio::task::JoinHandle<()>)> = None;
        loop {
            let desired = match self.settings.get().await {
                Ok(s) => audio_source(&s).map(|src| (src, vision_policy::camera_id(&s))),
                Err(e) => {
                    tracing::warn!(error = %e, "the doorstep ear could not read settings");
                    running.as_ref().map(|(s, c, _)| (s.clone(), c.clone()))
                }
            };
            let same = match (&running, &desired) {
                (Some((src, cam, task)), Some((want, want_cam))) => {
                    src == want && cam == want_cam && !task.is_finished()
                }
                (None, None) => true,
                _ => false,
            };
            if !same {
                if let Some((_, _, task)) = running.take() {
                    task.abort();
                    tracing::info!("the doorstep ear stopped listening");
                }
                if let Some((src, cam)) = desired {
                    tracing::info!(camera = %cam, "the doorstep ear is listening for deliveries");
                    let task = tokio::spawn(stream_forever(
                        src.clone(),
                        cam.clone(),
                        self.parts.clone(),
                        self.detector.clone(),
                        last_person.clone(),
                        announced.clone(),
                    ));
                    running = Some((src, cam, task));
                }
            }
            tokio::time::sleep(SETTINGS_POLL).await;
        }
    }
}

/// Notes when the camera last saw a person, from the bus.
async fn follow_people(bus: Arc<dyn EventBus>, last_person: Arc<Mutex<Option<Instant>>>) {
    let mut events = bus.subscribe();
    while let Some(event) = events.next().await {
        if let BusEvent::Camera(e) = event {
            if e.event_type == "person" {
                *last_person.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            }
        }
    }
}

/// Opens the audio stream, listens until it ends, and reopens it after [`RECONNECT_AFTER`].
async fn stream_forever(
    source: String,
    camera_id: String,
    parts: EarParts,
    detector: DetectorFactory,
    last_person: Arc<Mutex<Option<Instant>>>,
    announced: Arc<Mutex<Option<Instant>>>,
) {
    let (segments, mut queue) = mpsc::channel::<Vec<f32>>(1);
    let worker = {
        let camera_id = camera_id.clone();
        tokio::spawn(async move {
            while let Some(segment) = queue.recv().await {
                hear(&parts, &camera_id, &segment, &announced).await;
            }
        })
    };
    loop {
        let Some(vad) = detector() else {
            tracing::warn!(camera = %camera_id, "no speech detector could be loaded; the doorstep ear waits");
            tokio::time::sleep(RECONNECT_AFTER).await;
            continue;
        };
        match open_audio(&source) {
            Ok(mut process) => {
                let outcome = listen(&mut process.stdout, vad, &last_person, &segments).await;
                let reason = process.exit_reason().await;
                process.close().await;
                match outcome {
                    Ok(()) => {
                        tracing::warn!(camera = %camera_id, reason = %reason, "the doorstep audio ended; reopening it")
                    }
                    Err(e) => {
                        tracing::warn!(camera = %camera_id, error = %e, reason = %reason, "the doorstep audio failed; reopening it")
                    }
                }
            }
            Err(e) => {
                tracing::warn!(camera = %camera_id, error = %format!("{e:#}"), "the doorstep audio could not be opened")
            }
        }
        if worker.is_finished() {
            return;
        }
        tokio::time::sleep(RECONNECT_AFTER).await;
    }
}

fn open_audio(source: &str) -> Result<CaptureProcess> {
    let args = audio_args(source)?;
    CaptureProcess::spawn(&resolve_ffmpeg_bin(), &args, "ffmpeg", source)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pond_core::shared::services::in_process_event_bus::InProcessEventBus;
    use pond_core::user_data::mocks::mock_delivery_speech::{FixedDeliveryJudge, FixedTranscriber};
    use pond_core::user_data::mocks::mock_sensor::MockCameraStorage;

    /// Speech wherever the samples are loud.
    struct Loud;
    impl SpeechDetector for Loud {
        fn is_speech(&mut self, frame: &[f32]) -> bool {
            frame.iter().map(|s| s.abs()).sum::<f32>() / frame.len() as f32 > 0.05
        }
        fn reset(&mut self) {}
    }

    fn ear(
        line: &str,
        verdict: DeliveryVerdict,
    ) -> (
        EarParts,
        Arc<FixedTranscriber>,
        Arc<FixedDeliveryJudge>,
        Arc<MockCameraStorage>,
    ) {
        let transcriber = Arc::new(FixedTranscriber::new(line));
        let judge = Arc::new(FixedDeliveryJudge::new(verdict));
        let storage = Arc::new(MockCameraStorage::new());
        (
            EarParts {
                storage: storage.clone(),
                bus: Arc::new(InProcessEventBus::new()),
                registry: LiveCameraRegistry::new(),
                transcriber: transcriber.clone(),
                judge: judge.clone(),
            },
            transcriber,
            judge,
            storage,
        )
    }

    fn enabled() -> Settings {
        Settings {
            vision_enabled: true,
            cameras_enabled: true,
            vision_listen_for_deliveries: true,
            vision_camera_url: "rtsp://cam/stream".into(),
            ..Settings::default()
        }
    }

    #[test]
    fn the_ear_is_off_without_its_own_switch_and_both_consents() {
        assert_eq!(
            audio_source(&enabled()).as_deref(),
            Some("rtsp://cam/stream")
        );
        for off in [
            Settings {
                vision_listen_for_deliveries: false,
                ..enabled()
            },
            Settings {
                cameras_enabled: false,
                ..enabled()
            },
            Settings {
                vision_enabled: false,
                ..enabled()
            },
        ] {
            assert_eq!(audio_source(&off), None);
        }
        assert!(!Settings::default().vision_listen_for_deliveries);
    }

    #[test]
    fn its_own_audio_address_wins_over_the_camera_s() {
        let s = Settings {
            vision_audio_url: " http://mac:8090/mic.wav ".into(),
            ..enabled()
        };
        assert_eq!(audio_source(&s).as_deref(), Some("http://mac:8090/mic.wav"));
    }

    #[test]
    fn ffmpeg_is_asked_for_sixteen_khz_mono_and_never_takes_an_option_as_input() {
        let args = audio_args("rtsp://cam/stream").unwrap();
        assert!(args.windows(2).any(|w| w == ["-rtsp_transport", "tcp"]));
        assert!(args.windows(2).any(|w| w == ["-ar", "16000"]));
        assert!(args.windows(2).any(|w| w == ["-f", "s16le"]));
        assert!(audio_args("-i /etc/passwd").is_err());
        assert!(audio_args("clip.wav").unwrap().contains(&"-re".to_string()));
    }

    #[tokio::test]
    async fn a_courier_s_words_raise_one_confirmed_event_per_visit() {
        let (parts, _, judge, storage) = ear(
            "I have a parcel for you",
            DeliveryVerdict::Delivery("courier".into()),
        );
        let announced = Mutex::new(None);
        assert_eq!(
            hear(&parts, "camera-1", &[0.0; 16_000], &announced).await,
            Heard::Announced { confirmed: true }
        );
        assert_eq!(
            hear(&parts, "camera-1", &[0.0; 16_000], &announced).await,
            Heard::AlreadyAnnounced
        );
        assert_eq!(judge.asked(), 1);
        let events = storage.list_events("camera-1", 10).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, "delivery_speech");
        let meta: serde_json::Value =
            serde_json::from_str(events[0].metadata.as_deref().unwrap()).unwrap();
        assert_eq!(meta["phrase"], "parcel");
        assert_eq!(meta["confirmed"], true);
    }

    #[tokio::test]
    async fn speech_without_a_delivery_word_never_reaches_the_model() {
        let (parts, _, judge, storage) = ear(
            "good morning, is the gate open",
            DeliveryVerdict::Delivery(String::new()),
        );
        assert_eq!(
            hear(&parts, "camera-1", &[0.0; 16_000], &Mutex::new(None)).await,
            Heard::NoDeliveryWord
        );
        assert_eq!(judge.asked(), 0);
        assert!(storage
            .list_events("camera-1", 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn the_model_s_no_drops_it_and_an_unreadable_answer_announces_it_unconfirmed() {
        let (parts, _, _, storage) = ear(
            "my package came yesterday",
            DeliveryVerdict::NotADelivery("a call".into()),
        );
        assert_eq!(
            hear(&parts, "camera-1", &[0.0; 16_000], &Mutex::new(None)).await,
            Heard::NotADelivery
        );
        assert!(storage
            .list_events("camera-1", 10)
            .await
            .unwrap()
            .is_empty());
        let (parts, _, _, _) = ear(
            "sign here please",
            DeliveryVerdict::Unchecked("busy".into()),
        );
        assert_eq!(
            hear(&parts, "camera-1", &[0.0; 16_000], &Mutex::new(None)).await,
            Heard::Announced { confirmed: false }
        );
    }

    /// Quiet, `speech_secs` of loud samples, then quiet, as ffmpeg would write them.
    fn s16le(speech_secs: usize) -> Vec<u8> {
        let quiet = vec![0i16; SAMPLE_RATE];
        let loud = vec![8000i16; SAMPLE_RATE * speech_secs];
        [&quiet[..], &loud[..], &quiet[..], &quiet[..]]
            .concat()
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect()
    }

    #[tokio::test]
    async fn speech_is_cut_into_a_segment_only_while_someone_was_seen() {
        let (tx, mut rx) = mpsc::channel(4);
        let nobody = Mutex::new(None);
        listen(&s16le(2)[..], Box::new(Loud), &nobody, &tx)
            .await
            .unwrap();
        assert!(
            rx.try_recv().is_err(),
            "speech with nobody at the door was cut"
        );

        let someone = Mutex::new(Some(Instant::now()));
        listen(&s16le(2)[..], Box::new(Loud), &someone, &tx)
            .await
            .unwrap();
        let segment = rx.try_recv().expect("one segment");
        assert!(segment.len() >= 2 * SAMPLE_RATE, "{}", segment.len());
        assert!(rx.try_recv().is_err());
    }
}
