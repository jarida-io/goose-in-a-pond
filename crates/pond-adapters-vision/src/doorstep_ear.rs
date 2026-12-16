//! The doorstep camera's ear: listens to the camera's audio for someone at the door saying they
//! have a delivery, and records a `delivery_speech` camera event when the chat model agrees.
//!
//! Each camera has its own ear: the main camera's while `vision_listen_for_deliveries` is on, and
//! an extra camera's while its `listen_for_deliveries` is, all with vision and camera consent. The audio is
//! read from ffmpeg as 16 kHz mono and held only in memory: a speech detector marks where
//! someone speaks, and only while the camera has seen a person in the last
//! [`PERSON_WINDOW`](pond_core::user_data::services::delivery_speech::PERSON_WINDOW) is a segment
//! cut and written down. A transcript without a delivery word is dropped unasked; one with a
//! word goes to the model, and one event is recorded per visit.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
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
    delivery_phrase, is_looping, listening, SpeechSegmenter, CHUNK, DELIVERY_PROMPT, PERSON_WINDOW,
    SAMPLE_RATE,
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

/// One ear to run: the camera it listens for and where its audio comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarSpec {
    pub camera_id: String,
    pub source: String,
}

/// The audio address an ear uses: its own, else its camera's. A device path (`/dev/video2`)
/// carries pictures only, so a USB camera with no `alsa:` or `pulse:` source has no ear.
fn ear_source(audio_url: &str, camera_url: &str) -> Option<String> {
    let own = audio_url.trim();
    if !own.is_empty() {
        return Some(own.to_string());
    }
    let camera = camera_url.trim();
    (!camera.is_empty() && !camera.starts_with("/dev/")).then(|| camera.to_string())
}

/// Every ear the settings ask for: none without vision and camera consent.
pub fn ear_specs(s: &Settings) -> Vec<EarSpec> {
    if !(s.vision_enabled && s.cameras_enabled) {
        return Vec::new();
    }
    let main_id = vision_policy::camera_id(s);
    let mut out = Vec::new();
    if s.vision_listen_for_deliveries {
        match ear_source(&s.vision_audio_url, &s.vision_camera_url) {
            Some(source) => out.push(EarSpec {
                camera_id: main_id.clone(),
                source,
            }),
            None => {
                tracing::debug!(camera = %main_id, "listening is on but the camera has no audio source")
            }
        }
    }
    for camera in vision_policy::normalize_extra_cameras(&s.vision_extra_cameras, &main_id) {
        if !camera.listen_for_deliveries {
            continue;
        }
        match ear_source(&camera.audio_url, &camera.url) {
            Some(source) => out.push(EarSpec {
                camera_id: camera.id,
                source,
            }),
            None => {
                tracing::debug!(camera = %camera.id, "listening is on but the camera has no audio source")
            }
        }
    }
    out
}

/// ffmpeg argv that turns `input`'s audio into 16 kHz mono signed 16-bit samples on stdout.
/// `alsa:<device>` and `pulse:<source>` name a microphone on the pond itself.
fn audio_args(input: &str) -> Result<Vec<String>> {
    let (format, device) = match input.split_once(':') {
        Some(("alsa", device)) => (Some("alsa"), device),
        Some(("pulse", device)) => (Some("pulse"), device),
        _ => (None, input),
    };
    if device.is_empty() || device.starts_with('-') {
        bail!("the audio source must be a URL, a file or a device, not an option");
    }
    let mut args: Vec<String> = vec!["-nostdin".into(), "-loglevel".into(), "error".into()];
    if let Some(format) = format {
        args.extend(["-f".into(), format.into()]);
    } else if device.starts_with("rtsp://") {
        args.extend(["-rtsp_transport".into(), "tcp".into()]);
    } else if !device.contains("://") {
        // A recorded clip plays at its own speed, as the picture's does.
        args.push("-re".into());
    }
    args.extend(["-i".into(), device.to_string()]);
    args.extend(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"].map(String::from));
    Ok(args)
}

/// How one ear is doing, for the vision config route: how loud its audio is and when it last
/// heard speech. Nothing of what was said.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct EarStatus {
    pub camera_id: String,
    /// Loudness over the last second, in dBFS; `None` until audio arrives.
    pub level_dbfs: Option<f32>,
    /// Whether a person was seen recently enough for speech to be cut.
    pub listening: bool,
    pub last_speech_at: Option<chrono::DateTime<Utc>>,
}

fn ears() -> &'static Mutex<HashMap<String, EarStatus>> {
    static EARS: OnceLock<Mutex<HashMap<String, EarStatus>>> = OnceLock::new();
    EARS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn update_ear(camera_id: &str, change: impl FnOnce(&mut EarStatus)) {
    let mut ears = ears().lock().unwrap_or_else(|e| e.into_inner());
    let ear = ears
        .entry(camera_id.to_string())
        .or_insert_with(|| EarStatus {
            camera_id: camera_id.to_string(),
            level_dbfs: None,
            listening: false,
            last_speech_at: None,
        });
    change(ear);
}

/// Every running ear, by camera id.
pub fn ear_status() -> Vec<EarStatus> {
    let mut all: Vec<EarStatus> = ears()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .cloned()
        .collect();
    all.sort_by(|a, b| a.camera_id.cmp(&b.camera_id));
    all
}

/// dBFS of a mean square; silence floors at -120.
fn dbfs(mean_square: f64) -> f32 {
    (10.0 * mean_square.max(1e-12).log10()) as f32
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
    /// Whisper wrote nothing down, failed, or came back looping on one phrase.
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
    let transcript = match parts.transcriber.transcribe(segment, DELIVERY_PROMPT).await {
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
    if is_looping(&transcript) {
        tracing::info!(
            target: "giap::trace",
            kind = "doorstep_speech",
            camera = %camera_id,
            seconds,
            outcome = "looping",
            "doorstep speech came back as a loop, which is Whisper's, not what was said"
        );
        return Heard::Nothing;
    }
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
    camera_id: &str,
    mut audio: impl AsyncRead + Unpin,
    mut detector: Box<dyn SpeechDetector + Send>,
    last_person: impl Fn() -> Option<Instant>,
    segments: &mpsc::Sender<Vec<f32>>,
) -> Result<()> {
    let mut segmenter = SpeechSegmenter::new();
    let mut bytes = vec![0u8; CHUNK * 2];
    let mut chunk = vec![0f32; CHUNK];
    let (mut energy, mut counted) = (0f64, 0usize);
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
        let hearing = listening(last_person(), Instant::now());
        energy += chunk
            .iter()
            .map(|s| f64::from(*s) * f64::from(*s))
            .sum::<f64>();
        counted += chunk.len();
        if counted >= SAMPLE_RATE || speech {
            let level = (counted >= SAMPLE_RATE).then(|| dbfs(energy / counted as f64));
            update_ear(camera_id, |ear| {
                if let Some(level) = level {
                    ear.level_dbfs = Some(level);
                }
                ear.listening = hearing;
                if speech {
                    ear.last_speech_at = Some(Utc::now());
                }
            });
            if level.is_some() {
                (energy, counted) = (0.0, 0);
            }
        }
        if let Some(segment) = segmenter.push(&chunk, speech, hearing) {
            if segments.try_send(segment).is_err() {
                tracing::info!(
                    "a doorstep segment was dropped: the last one is still being written down"
                );
            }
        }
    }
}

/// Follows the settings and runs an ear per camera that is listening.
pub struct DoorstepEar {
    settings: Arc<dyn SettingsRepository>,
    parts: EarParts,
    detector: DetectorFactory,
}

/// When each camera last saw a person.
type LastPeople = Arc<Mutex<HashMap<String, Instant>>>;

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

    /// Runs for the life of the server: starts an ear for each camera the settings ask for,
    /// restarts one whose audio address changed, and stops one no longer asked for.
    pub async fn run(self) {
        let last_people: LastPeople = Arc::new(Mutex::new(HashMap::new()));
        tokio::spawn(follow_people(self.parts.bus.clone(), last_people.clone()));
        let mut running: HashMap<String, (String, tokio::task::JoinHandle<()>)> = HashMap::new();
        loop {
            let wanted = match self.settings.get().await {
                Ok(s) => Some(ear_specs(&s)),
                Err(e) => {
                    tracing::warn!(error = %e, "the doorstep ear could not read settings");
                    None
                }
            };
            if let Some(wanted) = wanted {
                running.retain(|camera_id, (source, task)| {
                    let keep = !task.is_finished()
                        && wanted
                            .iter()
                            .any(|w| &w.camera_id == camera_id && &w.source == source);
                    if !keep {
                        task.abort();
                        ears()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(camera_id);
                        tracing::info!(camera = %camera_id, "a doorstep ear stopped listening");
                    }
                    keep
                });
                for spec in wanted {
                    if running.contains_key(&spec.camera_id) {
                        continue;
                    }
                    tracing::info!(camera = %spec.camera_id, "a doorstep ear is listening for deliveries");
                    let task = tokio::spawn(stream_forever(
                        spec.source.clone(),
                        spec.camera_id.clone(),
                        self.parts.clone(),
                        self.detector.clone(),
                        last_people.clone(),
                    ));
                    running.insert(spec.camera_id, (spec.source, task));
                }
            }
            tokio::time::sleep(SETTINGS_POLL).await;
        }
    }
}

/// Notes when each camera last saw a person, from the bus.
async fn follow_people(bus: Arc<dyn EventBus>, last_people: LastPeople) {
    let mut events = bus.subscribe();
    while let Some(event) = events.next().await {
        if let BusEvent::Camera(e) = event {
            if e.event_type == "person" {
                last_people
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(e.camera_id, Instant::now());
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
    last_people: LastPeople,
) {
    let (segments, mut queue) = mpsc::channel::<Vec<f32>>(1);
    let worker = {
        let camera_id = camera_id.clone();
        tokio::spawn(async move {
            let announced = Mutex::new(None);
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
                let outcome = listen(
                    &camera_id,
                    &mut process.stdout,
                    vad,
                    || {
                        last_people
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(&camera_id)
                            .copied()
                    },
                    &segments,
                )
                .await;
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
    use pond_core::user_data::domain::vision::CameraSource;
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
    ) -> (EarParts, Arc<FixedDeliveryJudge>, Arc<MockCameraStorage>) {
        let judge = Arc::new(FixedDeliveryJudge::new(verdict));
        let storage = Arc::new(MockCameraStorage::new());
        (
            EarParts {
                storage: storage.clone(),
                bus: Arc::new(InProcessEventBus::new()),
                registry: LiveCameraRegistry::new(),
                transcriber: Arc::new(FixedTranscriber::new(line)),
                judge: judge.clone(),
            },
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

    fn spec(camera_id: &str, source: &str) -> EarSpec {
        EarSpec {
            camera_id: camera_id.into(),
            source: source.into(),
        }
    }

    #[test]
    fn the_main_ear_is_off_without_its_own_switch_and_both_consents() {
        assert_eq!(
            ear_specs(&enabled()),
            [spec("camera-1", "rtsp://cam/stream")]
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
            assert!(ear_specs(&off).is_empty());
        }
        assert!(!Settings::default().vision_listen_for_deliveries);
    }

    #[test]
    fn its_own_audio_address_wins_and_a_usb_camera_has_none_of_its_own() {
        let own = Settings {
            vision_audio_url: " http://mac:8090/mic.wav ".into(),
            ..enabled()
        };
        assert_eq!(
            ear_specs(&own),
            [spec("camera-1", "http://mac:8090/mic.wav")]
        );
        let usb = Settings {
            vision_camera_url: "/dev/video0".into(),
            ..enabled()
        };
        assert!(ear_specs(&usb).is_empty());
    }

    #[test]
    fn each_extra_camera_that_listens_gets_its_own_ear() {
        let cam = |id: &str, url: &str, audio: &str, listen: bool| CameraSource {
            id: id.into(),
            url: url.into(),
            audio_url: audio.into(),
            listen_for_deliveries: listen,
        };
        let s = Settings {
            vision_extra_cameras: vec![
                cam("gate", "/dev/video2", "alsa:hw:CARD=C920", true),
                cam("garden", "rtsp://garden", "", true),
                cam("garage", "rtsp://garage", "", false),
            ],
            ..enabled()
        };
        assert_eq!(
            ear_specs(&s),
            [
                spec("camera-1", "rtsp://cam/stream"),
                spec("gate", "alsa:hw:CARD=C920"),
                spec("garden", "rtsp://garden"),
            ]
        );
    }

    #[test]
    fn ffmpeg_is_asked_for_sixteen_khz_mono_and_never_takes_an_option_as_input() {
        let args = audio_args("rtsp://cam/stream").unwrap();
        assert!(args.windows(2).any(|w| w == ["-rtsp_transport", "tcp"]));
        assert!(args.windows(2).any(|w| w == ["-ar", "16000"]));
        assert!(args.windows(2).any(|w| w == ["-f", "s16le"]));
        assert!(audio_args("-i /etc/passwd").is_err());
        assert!(audio_args("alsa:-i").is_err());
        assert!(audio_args("clip.wav").unwrap().contains(&"-re".to_string()));
    }

    #[test]
    fn a_microphone_on_the_pond_is_opened_through_alsa_or_pulse() {
        let alsa = audio_args("alsa:hw:CARD=C920,DEV=0").unwrap();
        assert!(alsa
            .windows(4)
            .any(|w| w == ["-f", "alsa", "-i", "hw:CARD=C920,DEV=0"]));
        assert!(!alsa.contains(&"-re".to_string()));
        let pulse = audio_args("pulse:alsa_input.usb-board").unwrap();
        assert!(pulse
            .windows(4)
            .any(|w| w == ["-f", "pulse", "-i", "alsa_input.usb-board"]));
    }

    #[test]
    fn loudness_reads_in_dbfs() {
        assert!((dbfs(1.0) - 0.0).abs() < 1e-3);
        assert!((dbfs(0.01) + 20.0).abs() < 1e-3);
        assert_eq!(dbfs(0.0), -120.0);
    }

    #[tokio::test]
    async fn a_courier_s_words_raise_one_confirmed_event_per_visit() {
        let (parts, judge, storage) = ear(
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
    async fn whisper_is_primed_with_a_courier_s_words() {
        let transcriber = Arc::new(FixedTranscriber::new("a parcel for you"));
        let (mut parts, _, _) = ear("", DeliveryVerdict::Delivery(String::new()));
        parts.transcriber = transcriber.clone();
        hear(&parts, "camera-1", &[0.0; 16_000], &Mutex::new(None)).await;
        assert_eq!(transcriber.heard(), 1);
        assert_eq!(transcriber.prompt().as_deref(), Some(DELIVERY_PROMPT));
        assert!(DELIVERY_PROMPT.to_lowercase().contains("parcel"));
    }

    #[tokio::test]
    async fn a_looping_transcript_never_reaches_the_model() {
        let (parts, judge, storage) = ear(
            "you can sign here, you can sign here, you can sign here",
            DeliveryVerdict::Delivery(String::new()),
        );
        assert_eq!(
            hear(&parts, "camera-1", &[0.0; 16_000], &Mutex::new(None)).await,
            Heard::Nothing
        );
        assert_eq!(judge.asked(), 0);
        assert!(storage
            .list_events("camera-1", 10)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn speech_without_a_delivery_word_never_reaches_the_model() {
        let (parts, judge, storage) = ear(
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
        let (parts, _, storage) = ear(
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
        let (parts, _, _) = ear(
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
        listen("door-test", &s16le(2)[..], Box::new(Loud), || None, &tx)
            .await
            .unwrap();
        assert!(
            rx.try_recv().is_err(),
            "speech with nobody at the door was cut"
        );

        let seen = Instant::now();
        listen(
            "door-test",
            &s16le(2)[..],
            Box::new(Loud),
            || Some(seen),
            &tx,
        )
        .await
        .unwrap();
        let segment = rx.try_recv().expect("one segment");
        assert!(segment.len() >= 2 * SAMPLE_RATE, "{}", segment.len());
        assert!(rx.try_recv().is_err());

        let status = ear_status();
        let door = status
            .iter()
            .find(|e| e.camera_id == "door-test")
            .expect("its ear reports");
        assert!(door.level_dbfs.is_some());
        assert!(door.last_speech_at.is_some());
    }
}
