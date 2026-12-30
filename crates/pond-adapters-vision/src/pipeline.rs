//! Frames → motion → optional classifier → `CameraEvent`, persisted then published exactly as
//! `POST /api/v1/camera/events` does. With a detector that says where things are, people are
//! followed from frame to frame instead: one event per person, and their face matched until known.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use pond_core::shared::domain::session_activity::{PresenceTransition, ProfilePresence};
use pond_core::shared::ports::event_bus::{BusEvent, EventBus};
use pond_core::user_data::domain::face_recognition::{BoundingBox, FaceLandmarks};
use pond_core::user_data::domain::sensor::CameraEvent;
use pond_core::user_data::domain::session::IdentificationSource;
use pond_core::user_data::domain::vision::{
    CapturedFrame, DetectedObject, EventSignals, FractionBox, Frame, ParcelVerdict,
};
use pond_core::user_data::ports::camera_storage::CameraStorage;
use pond_core::user_data::ports::face_recognition::FaceRecognition;
use pond_core::user_data::ports::vision::{FrameSource, ParcelJudge, VisionClassifier};
use pond_core::user_data::services::face_recognition_slot::FaceRecognitionSlot;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::annotate::FrameAnnotation;
use crate::jpeg_decode::{decode_rgb, LumaDecoder};
use crate::live_feed::LiveCameraRegistry;
use crate::motion::{MotionConfig, MotionDetector};
use crate::parcel::{ParcelChange, ParcelWatch};
use crate::scene::{SceneChange, SceneWatch};
use crate::tracker::{PersonTracker, Track, TrackChange};

#[derive(Clone)]
pub struct VisionPipelineConfig {
    /// The `camera_id` on emitted events, which automation rules match on.
    pub camera_id: String,
    pub motion: MotionConfig,
    /// Minimum gap between events; `None` follows the registry's live cooldown setting.
    pub min_event_interval: Option<Duration>,
    /// Save the triggering frame as the event's `snapshot_path` JPEG; `None` writes nothing.
    pub snapshots: Option<crate::snapshot::SnapshotConfig>,
    /// Looks at each parcel candidate before it is announced; `None` announces them unchecked.
    pub parcel_judge: Option<Arc<dyn ParcelJudge>>,
}

impl std::fmt::Debug for VisionPipelineConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VisionPipelineConfig")
            .field("camera_id", &self.camera_id)
            .field("motion", &self.motion)
            .field("min_event_interval", &self.min_event_interval)
            .field("snapshots", &self.snapshots)
            .field("parcel_judge", &self.parcel_judge.is_some())
            .finish()
    }
}

impl Default for VisionPipelineConfig {
    fn default() -> Self {
        Self {
            camera_id: "camera-1".to_string(),
            motion: MotionConfig::default(),
            min_event_interval: None,
            snapshots: None,
            parcel_judge: None,
        }
    }
}

/// How often the detector looks while it is looking: the hardware analysis branch's rate.
const CHECK_EVERY: Duration = Duration::from_millis(1000 / crate::gst::ANALYSIS_FPS as u64);

/// How long the detector keeps looking after the last motion while nobody is in view.
const LOOK_AFTER_MOTION: Duration = Duration::from_secs(5);

/// Change that sets the detector looking, below the motion events' threshold: a person across
/// the room changes a few percent of the grid, and a look costs the GPU about 8 ms.
const LOOK_ON_CHANGE: f64 = 0.02;

/// Face matches tried per person before giving up on them: a back turned stays unknown.
const FACE_TRIES: u32 = 5;

/// The wait between one person's face tries.
const FACE_RETRY: Duration = Duration::from_secs(1);

/// The recognition to match with now, or `None` without one. Logs when matching is skipped
/// because the models are not ready, and again when they arrive, rather than on every frame.
fn ready_face(
    slot: Option<&FaceRecognitionSlot>,
    camera: &str,
    waiting_logged: &mut bool,
) -> Option<Arc<dyn FaceRecognition>> {
    match slot?.current() {
        Ok(face) => {
            if std::mem::take(waiting_logged) {
                tracing::info!(
                    kind = "vision_face_matching_resumed",
                    camera,
                    "face recognition is ready; camera events carry face matches again"
                );
            }
            Some(face)
        }
        Err(why) => {
            if !*waiting_logged {
                *waiting_logged = true;
                tracing::info!(
                    kind = "vision_face_matching_skipped",
                    camera,
                    reason = %why,
                    "face recognition is not ready; camera events carry no face match until it is"
                );
            }
            None
        }
    }
}

/// What one face match found, as events and the live view carry it.
#[derive(Debug, Clone, Default)]
struct FaceOutcome {
    detected: bool,
    unknown: bool,
    profile: Option<String>,
    confidence: Option<f32>,
    bbox: Option<BoundingBox>,
    landmarks: Option<FaceLandmarks>,
}

async fn identify_face(face_rec: &dyn FaceRecognition, jpeg: &[u8], camera: &str) -> FaceOutcome {
    let details = match face_rec.identify_with_diagnostics(jpeg, None).await {
        Ok(details) => details,
        Err(e) => {
            tracing::warn!(camera, error = %e, "face identification failed");
            return FaceOutcome::default();
        }
    };
    // No embedding means the frame failed the face model's quality gate (blur, glare, a blank
    // frame) and was never compared with anyone: not a stranger, only not checked yet.
    let compared = details.embedding.is_some();
    let ident = details.identification;
    let mut outcome = FaceOutcome {
        bbox: details.bbox,
        landmarks: details.landmarks,
        ..Default::default()
    };
    if ident.identified {
        tracing::info!(
            camera,
            profile = ?ident.profile_id,
            confidence = ?ident.confidence,
            "face identified in vision event"
        );
        outcome.detected = true;
        outcome.profile = ident.profile_id;
        outcome.confidence = ident.confidence;
    } else if !compared && (outcome.bbox.is_some() || outcome.landmarks.is_some()) {
        tracing::info!(
            camera,
            "a face was seen, but the frame was not sharp enough to check who it is"
        );
        outcome.detected = true;
    } else if outcome.bbox.is_some() || outcome.landmarks.is_some() || ident.confidence.is_some() {
        tracing::info!(
            camera,
            confidence = ?ident.confidence,
            "unrecognized face detected in vision event"
        );
        outcome.detected = true;
        outcome.unknown = true;
        outcome.confidence = ident.confidence;
    }
    outcome
}

/// The picture's width and height from its header alone.
fn jpeg_size(jpeg: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::with_format(std::io::Cursor::new(jpeg), image::ImageFormat::Jpeg)
        .into_dimensions()
        .ok()
}

/// Whether the face found in `jpeg` is `track`'s: inside their box, or they are the only person.
fn face_belongs(face: &FaceOutcome, track: &Track, people: usize, jpeg: &[u8]) -> bool {
    let (Some(bbox), true) = (face.bbox, people > 1) else {
        return true;
    };
    let Some((w, h)) = jpeg_size(jpeg) else {
        return false;
    };
    let cx = (bbox.x as f32 + bbox.width as f32 / 2.0) / w as f32;
    let cy = (bbox.y as f32 + bbox.height as f32 / 2.0) / h as f32;
    track.bbox.contains(cx, cy)
}

/// The picture the detector reads: the hardware's own, else the raw frame, else the JPEG decoded.
fn detector_picture(
    analysis: Option<Frame>,
    raw: Option<&Frame>,
    jpeg: Option<&[u8]>,
    captured_at: DateTime<Utc>,
) -> Option<Frame> {
    analysis
        .or_else(|| raw.cloned())
        .or_else(|| jpeg.and_then(|bytes| decode_rgb(bytes, captured_at).ok()))
}

/// The best label above `floor` among `objects`, the way events name what moved. Never
/// `package`: one look cannot tell a parcel left from a bag carried past, so only the
/// [`ParcelWatch`] raises that event.
fn best_label(objects: &[DetectedObject], floor: f64) -> Option<(String, f64)> {
    objects
        .iter()
        .filter(|o| o.confidence >= floor && o.label != PACKAGE)
        .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
        .map(|o| (o.label.clone(), o.confidence))
}

/// The detector's label for a parcel candidate, and the events the [`ParcelWatch`] raises.
const PACKAGE: &str = "package";
const PACKAGE_REMOVED: &str = "package_removed";

/// Who the detector is following, and when it last looked.
#[derive(Default)]
struct PeopleWatch {
    tracker: PersonTracker,
    parcels: ParcelWatch,
    last_check: Option<Instant>,
    moved_at: Option<Instant>,
    /// The most that changed since the detector last looked, for the motion event it may name.
    pending_motion: Option<f64>,
    /// The capture sends its own detector pictures at the detector's rate, so wait for those.
    paced_by_capture: bool,
    faces: HashMap<u64, FaceTries>,
}

/// One followed person's face matching so far.
struct FaceTries {
    tries: u32,
    next_at: Instant,
    done: bool,
    /// Their first event had a face too blurred to compare, so a stranger is still to be told.
    unchecked: bool,
}

impl PeopleWatch {
    /// A change worth a motion event, which the next look names.
    fn moved(&mut self, changed_fraction: f64, now: Instant) {
        self.moved_at = Some(now);
        self.pending_motion = Some(
            self.pending_motion
                .map_or(changed_fraction, |m| m.max(changed_fraction)),
        );
    }

    /// Look while someone is followed, something moved lately, or a parcel is being watched,
    /// at the detector's rate.
    fn due(&self, now: Instant, picture_attached: bool) -> bool {
        let looking = self.tracker.following()
            || self
                .moved_at
                .is_some_and(|at| now.duration_since(at) < LOOK_AFTER_MOTION)
            || self.parcels.wants_look(self.last_check, now);
        let paced = if self.paced_by_capture {
            picture_attached
        } else {
            self.last_check
                .is_none_or(|at| now.duration_since(at) >= CHECK_EVERY)
        };
        looking && paced
    }

    /// Confirmed people not yet announced, or whose face is still unknown and due another try.
    fn faces_due(&self, now: Instant) -> Vec<u64> {
        self.tracker
            .confirmed()
            .filter(|t| {
                self.faces
                    .get(&t.id)
                    .is_none_or(|f| !f.done && f.tries < FACE_TRIES && now >= f.next_at)
            })
            .map(|t| t.id)
            .collect()
    }
}

/// Which watcher saw a parcel: the detector's `package` boxes, or a change in the empty scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParcelSource {
    Detector,
    Scene,
}

impl ParcelSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Detector => "detector",
            Self::Scene => "scene",
        }
    }
}

/// What either watcher reports about a parcel.
enum Sighting {
    Left {
        source: ParcelSource,
        id: u64,
        bbox: FractionBox,
        confidence: Option<f64>,
    },
    Removed {
        source: ParcelSource,
        id: u64,
    },
}

/// A parcel the household was told of, so the other watcher's sighting of it is not a second.
struct Announced {
    source: ParcelSource,
    id: u64,
    bbox: FractionBox,
}

/// The frame a sighting is recorded against.
struct FrameAt<'a> {
    jpeg: Option<&'a [u8]>,
    captured_at: DateTime<Utc>,
    changed_fraction: Option<f64>,
    classify_ms: u64,
}

/// Longest the picture model is waited for, for one candidate.
const JUDGE_WAIT: Duration = Duration::from_secs(30);

/// Longest an ended pipeline waits for its last parcels. A check still running then finishes on
/// its own: the camera's reconnect must not wait for the picture model.
const DESK_CLOSES_WITHIN: Duration = Duration::from_secs(1);

/// What one frame showed of the parcels, kept for the desk.
struct SightingBatch {
    sightings: Vec<Sighting>,
    jpeg: Option<Arc<Vec<u8>>>,
    captured_at: DateTime<Utc>,
    changed_fraction: Option<f64>,
    classify_ms: u64,
}

/// Checks and announces parcels beside the frame loop, in the order they were seen: the picture
/// model can take [`JUDGE_WAIT`] a candidate, and the camera must keep watching meanwhile.
struct ParcelDesk {
    batches: Option<mpsc::UnboundedSender<SightingBatch>>,
    worker: Option<JoinHandle<()>>,
    recorded_at: Arc<Mutex<Option<Instant>>>,
}

impl ParcelDesk {
    fn open(
        storage: Arc<dyn CameraStorage>,
        bus: Arc<dyn EventBus>,
        registry: LiveCameraRegistry,
        cfg: VisionPipelineConfig,
    ) -> Self {
        let (batches, mut waiting) = mpsc::unbounded_channel::<SightingBatch>();
        let recorded_at = Arc::new(Mutex::new(None));
        let recorded = recorded_at.clone();
        let worker = tokio::spawn(async move {
            let mut announced: Vec<Announced> = Vec::new();
            while let Some(batch) = waiting.recv().await {
                let at = FrameAt {
                    jpeg: batch.jpeg.as_deref().map(Vec::as_slice),
                    captured_at: batch.captured_at,
                    changed_fraction: batch.changed_fraction,
                    classify_ms: batch.classify_ms,
                };
                if announce_sightings(
                    batch.sightings,
                    &mut announced,
                    at,
                    storage.as_ref(),
                    bus.as_ref(),
                    &registry,
                    &cfg,
                )
                .await
                {
                    *recorded.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                }
            }
        });
        Self {
            batches: Some(batches),
            worker: Some(worker),
            recorded_at,
        }
    }

    fn take(&self, batch: SightingBatch) {
        if batch.sightings.is_empty() {
            return;
        }
        if let Some(batches) = &self.batches {
            let _ = batches.send(batch);
        }
    }

    /// When it last recorded an event, which holds back the loop's own as any event does.
    fn recorded_at(&self) -> Option<Instant> {
        *self.recorded_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn close(mut self) {
        self.batches = None;
        if let Some(worker) = self.worker.take() {
            let _ = tokio::time::timeout(DESK_CLOSES_WITHIN, worker).await;
        }
    }
}

impl Drop for ParcelDesk {
    /// A pipeline stopped by a changed setting or withdrawn consent announces nothing more.
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.abort();
        }
    }
}

/// Whether two boxes are one parcel seen twice: they overlap, or one holds the other's centre.
fn same_place(a: &FractionBox, b: &FractionBox) -> bool {
    let centre = |r: &FractionBox| (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let ((ax, ay), (bx, by)) = (centre(a), centre(b));
    a.iou(b) > 0.1 || a.contains(bx, by) || b.contains(ax, ay)
}

/// What the picture model makes of a candidate, waited for at most [`JUDGE_WAIT`].
async fn judged(
    judge: Option<&dyn ParcelJudge>,
    jpeg: Option<&[u8]>,
    bbox: FractionBox,
) -> ParcelVerdict {
    let (Some(judge), Some(jpeg)) = (judge, jpeg) else {
        return ParcelVerdict::Unchecked(
            if judge.is_none() {
                "no picture model"
            } else {
                "no picture of it"
            }
            .to_string(),
        );
    };
    // The close-up when it can be made, else the whole frame: never nothing to look at.
    let (picture, region) = match crate::close_up::close_up(jpeg, bbox) {
        Ok(close) => close,
        Err(e) => {
            tracing::warn!(error = %e, "a parcel candidate's close-up could not be made; judging the whole frame");
            (jpeg.to_vec(), bbox)
        }
    };
    tokio::time::timeout(JUDGE_WAIT, judge.judge(&picture, region))
        .await
        .unwrap_or_else(|_| ParcelVerdict::Unchecked("the picture model took too long".to_string()))
}

/// Announces each new parcel once (checked by the picture model first, dropped when it says
/// there is none) and each announced parcel's removal; whether any event was recorded.
async fn announce_sightings(
    sightings: Vec<Sighting>,
    announced: &mut Vec<Announced>,
    at: FrameAt<'_>,
    storage: &dyn CameraStorage,
    bus: &dyn EventBus,
    registry: &LiveCameraRegistry,
    cfg: &VisionPipelineConfig,
) -> bool {
    let mut recorded = false;
    // Parcels are not delivered in the dark, and a night picture throws up shapes that are not
    // there: after dark a parcel is logged, never announced.
    let daylight = registry.bus_config().daylight.is_daylight(at.captured_at);
    for sighting in sightings {
        if !daylight {
            match &sighting {
                Sighting::Left { source, id, .. } => {
                    tracing::info!(camera = %cfg.camera_id, parcel = id, source = source.as_str(), "a parcel seen after dark; not announced");
                }
                Sighting::Removed { source, id } => {
                    announced.retain(|a| !(a.source == *source && a.id == *id));
                    tracing::info!(camera = %cfg.camera_id, parcel = id, source = source.as_str(), "a parcel gone after dark; not announced");
                }
            }
            continue;
        }
        let (event_type, confidence, extra) = match sighting {
            Sighting::Left {
                source,
                id,
                bbox,
                confidence,
            } => {
                if announced.iter().any(|a| same_place(&a.bbox, &bbox)) {
                    tracing::info!(camera = %cfg.camera_id, parcel = id, source = source.as_str(), "a parcel already announced was seen again");
                    continue;
                }
                let verdict = judged(cfg.parcel_judge.as_deref(), at.jpeg, bbox).await;
                let (confirmed, reason) = match &verdict {
                    ParcelVerdict::Parcel(reason) => (true, reason.clone()),
                    ParcelVerdict::Unchecked(why) => (false, why.clone()),
                    ParcelVerdict::NotAParcel(reason) => {
                        tracing::info!(camera = %cfg.camera_id, parcel = id, source = source.as_str(), reason = %reason, "the picture model saw no parcel; nothing announced");
                        continue;
                    }
                };
                tracing::info!(camera = %cfg.camera_id, parcel = id, source = source.as_str(), confirmed, reason = %reason, "parcel left in view");
                announced.push(Announced { source, id, bbox });
                (
                    PACKAGE,
                    confidence,
                    vec![
                        ("parcel_id", serde_json::json!(id)),
                        ("parcel_source", serde_json::json!(source.as_str())),
                        ("confirmed", serde_json::json!(confirmed)),
                        ("judge_reason", serde_json::json!(reason)),
                    ],
                )
            }
            Sighting::Removed { source, id } => {
                let Some(at_index) = announced
                    .iter()
                    .position(|a| a.source == source && a.id == id)
                else {
                    continue;
                };
                announced.remove(at_index);
                tracing::info!(camera = %cfg.camera_id, parcel = id, source = source.as_str(), "parcel taken from view");
                (
                    PACKAGE_REMOVED,
                    None,
                    vec![
                        ("parcel_id", serde_json::json!(id)),
                        ("parcel_source", serde_json::json!(source.as_str())),
                    ],
                )
            }
        };
        let draft = Draft {
            event_type: event_type.to_string(),
            confidence,
            changed_fraction: at.changed_fraction,
            face: FaceOutcome::default(),
            jpeg: at.jpeg,
            captured_at: at.captured_at,
            classify_ms: at.classify_ms,
            face_ms: 0,
            track: None,
            extra,
        };
        recorded |= record(draft, storage, bus, registry, cfg).await;
    }
    recorded
}

/// One event, ready to record.
struct Draft<'a> {
    event_type: String,
    confidence: Option<f64>,
    changed_fraction: Option<f64>,
    face: FaceOutcome,
    jpeg: Option<&'a [u8]>,
    captured_at: DateTime<Utc>,
    classify_ms: u64,
    face_ms: u64,
    track: Option<u64>,
    /// More metadata the event carries, such as a parcel's id and what checked it.
    extra: Vec<(&'static str, serde_json::Value)>,
}

/// Annotate the live view, filter, snapshot, persist and publish; whether the event was recorded.
async fn record(
    draft: Draft<'_>,
    storage: &dyn CameraStorage,
    bus: &dyn EventBus,
    registry: &LiveCameraRegistry,
    cfg: &VisionPipelineConfig,
) -> bool {
    let face = draft.face;
    let identified_name = face
        .profile
        .as_deref()
        .and_then(|pid| registry.resolve_profile_name(pid));
    registry.update_annotation(
        &cfg.camera_id,
        FrameAnnotation {
            camera_id: cfg.camera_id.clone(),
            event_type: Some(draft.event_type.clone()),
            event_confidence: draft.confidence,
            changed_fraction: draft.changed_fraction,
            face_detected: face.detected,
            face_unknown: face.unknown,
            identified_profile: face.profile.clone(),
            identified_name: identified_name.clone(),
            face_confidence: face.confidence,
            face_bbox: face.bbox,
            face_landmarks: face.landmarks,
            measured_fps: registry.measured_fps(&cfg.camera_id),
            updated_at: Some(draft.captured_at),
        },
    );

    if !registry.bus_config().passes(EventSignals {
        event_type: &draft.event_type,
        face_detected: face.detected,
        face_recognized: face.profile.is_some(),
        face_unknown: face.unknown,
    }) {
        return false;
    }

    // After the filter, so a dropped event writes nothing and prunes no kept snapshot.
    // Best-effort: a failed snapshot write must never suppress the event.
    let snapshot_path = cfg.snapshots.as_ref().and_then(|snap_cfg| {
        let bytes = draft.jpeg?;
        match crate::snapshot::write_snapshot_jpeg(
            snap_cfg,
            &cfg.camera_id,
            draft.captured_at,
            bytes,
        ) {
            Ok(path) => Some(path.to_string_lossy().into_owned()),
            Err(e) => {
                tracing::warn!(camera = %cfg.camera_id, error = %e, "snapshot write failed");
                None
            }
        }
    });

    let mut metadata = serde_json::json!({
        "source": "vision",
        "face_detected": face.detected,
        "face_unknown": face.unknown,
    });
    if let Some(fraction) = draft.changed_fraction {
        metadata["changed_fraction"] = serde_json::json!(fraction);
    }
    if let Some(track) = draft.track {
        metadata["track_id"] = serde_json::json!(track);
    }
    for (key, value) in draft.extra {
        metadata[key] = value;
    }
    if let Some(ref pid) = face.profile {
        metadata["identified_profile"] = serde_json::json!(pid);
    }
    if let Some(ref name) = identified_name {
        metadata["identified_name"] = serde_json::json!(name);
    }
    if let Some(conf) = face.confidence {
        metadata["face_confidence"] = serde_json::json!(conf);
    }
    if let Some(bbox) = face.bbox {
        metadata["face_bbox"] = serde_json::json!({
            "x": bbox.x,
            "y": bbox.y,
            "width": bbox.width,
            "height": bbox.height,
        });
    }
    if let Some(ref lm) = face.landmarks {
        metadata["face_landmarks"] = serde_json::json!({
            "left_eye": lm.left_eye,
            "right_eye": lm.right_eye,
            "nose": lm.nose,
            "left_mouth": lm.left_mouth,
            "right_mouth": lm.right_mouth,
        });
    }

    let mut event = CameraEvent {
        id: None,
        camera_id: cfg.camera_id.clone(),
        event_type: draft.event_type,
        confidence: draft.confidence,
        snapshot_path,
        metadata: Some(metadata.to_string()),
        acknowledged: false,
        created_at: Utc::now(),
    };

    // Persist first, then publish — same contract as the camera route.
    match storage.record_event(event.clone()).await {
        Ok(id) => {
            event.id = Some(id);
            // From the frame's arrival to now: what a household waits for an event.
            let latency_ms = (Utc::now() - draft.captured_at).num_milliseconds();
            tracing::info!(
                camera = %cfg.camera_id,
                event_type = %event.event_type,
                changed_fraction = ?draft.changed_fraction,
                face_detected = face.detected,
                track = ?draft.track,
                latency_ms,
                classify_ms = draft.classify_ms,
                face_ms = draft.face_ms,
                "vision event detected"
            );
            registry.publish_event(event.clone());
            bus.publish(BusEvent::Camera(event));
            if let Some(profile_id) = face.profile {
                bus.publish(BusEvent::Presence(ProfilePresence {
                    profile_id,
                    transition: PresenceTransition::Arrived,
                    source: IdentificationSource::Face,
                    confidence: face.confidence,
                    session_id: format!("camera:{}", cfg.camera_id),
                    at: Utc::now(),
                }));
            }
            true
        }
        Err(e) => {
            tracing::warn!(camera = %cfg.camera_id, error = %e, "failed to persist camera event");
            false
        }
    }
}

/// Run until the frame source ends (`Ok`) or fails (`Err`); spawn once per camera.
pub async fn run_vision_pipeline(
    source: &mut dyn FrameSource,
    classifier: Option<Arc<dyn VisionClassifier>>,
    face_recognizer: Option<Arc<FaceRecognitionSlot>>,
    storage: Arc<dyn CameraStorage>,
    bus: Arc<dyn EventBus>,
    registry: &LiveCameraRegistry,
    cfg: VisionPipelineConfig,
) -> anyhow::Result<()> {
    let mut detector = MotionDetector::new(cfg.motion.clone());
    let mut luma_decoder = LumaDecoder::default();
    let mut last_event = last_recorded_event(storage.as_ref(), &cfg.camera_id).await;
    let mut last_luma_decode: Option<Instant> = None;
    let locator = classifier.clone().filter(|c| c.locates());
    let mut people = PeopleWatch::default();
    let mut scene = SceneWatch::new(&cfg.camera_id);
    let desk = ParcelDesk::open(storage.clone(), bus.clone(), registry.clone(), cfg.clone());
    tracing::info!(
        camera = %cfg.camera_id,
        follows_people = locator.is_some(),
        "vision pipeline started"
    );
    // Recognition may still be downloading; said once when matching stops and once when it starts.
    let mut face_waiting_logged = false;

    let ended = loop {
        let captured = match source.next_frame().await {
            Ok(Some(f)) => f,
            Ok(None) => break Ok(()),
            Err(e) => {
                tracing::warn!(camera = %cfg.camera_id, error = %e, "frame read failed; stopping");
                break Err(e);
            }
        };
        let captured_at = captured.captured_at();

        // One JPEG per frame, shared by the live feed, snapshots and face recognition.
        let (jpeg, raw, luma, analysis) = match captured {
            CapturedFrame::Raw(frame) => match crate::snapshot::frame_to_jpeg_bytes(&frame) {
                Ok(bytes) => (Some(Arc::new(bytes)), Some(frame), None, None),
                Err(e) => {
                    tracing::debug!(camera = %cfg.camera_id, error = %e, "frame could not be encoded");
                    (None, Some(frame), None, None)
                }
            },
            CapturedFrame::Jpeg(j) => (Some(j.jpeg), None, j.luma, j.analysis),
        };
        if let Some(bytes) = &jpeg {
            registry.update_frame(&cfg.camera_id, bytes.clone());
        }

        let bus_cfg = registry.bus_config();
        let min_interval = cfg
            .min_event_interval
            .unwrap_or(Duration::from_secs(bus_cfg.min_event_interval_secs));
        last_event = last_event.max(desk.recorded_at());
        let in_cooldown = last_event.is_some_and(|at| at.elapsed() < min_interval);

        // During cooldown at high FPS, throttle CPU JPEG luma decoding to ~5 Hz.
        if in_cooldown
            && raw.is_none()
            && luma.is_none()
            && last_luma_decode.is_some_and(|t| t.elapsed() < Duration::from_millis(180))
        {
            continue;
        }

        let observed = match (&raw, &luma, &jpeg) {
            (Some(frame), _, _) => detector.observe(frame),
            (None, Some(plane), _) => detector.observe_luma(plane, captured_at),
            (None, None, Some(bytes)) => {
                last_luma_decode = Some(Instant::now());
                match luma_decoder.decode(bytes) {
                    Ok(plane) => detector.observe_luma(plane, captured_at),
                    Err(e) => {
                        tracing::debug!(camera = %cfg.camera_id, error = %e, "camera jpeg could not be decoded");
                        None
                    }
                }
            }
            (None, None, None) => None,
        };
        let min_classifier_conf = bus_cfg.classifier_confidence_threshold;
        let jpeg_bytes = jpeg.as_deref().map(Vec::as_slice);
        let motion_fallback = |fraction: f64| ("motion".to_string(), Some(fraction.min(1.0)));

        let (mut event_type, confidence, changed_fraction, classify_ms) = match &locator {
            // People are followed while anything moves or anyone is in view; what else moved is
            // named by the same look.
            Some(locator) => {
                let now = Instant::now();
                if let Some(fraction) = observed {
                    people.moved(fraction, now);
                } else if detector
                    .last_change()
                    .is_some_and(|f| f >= LOOK_ON_CHANGE.min(cfg.motion.changed_fraction))
                {
                    people.moved_at = Some(now);
                }
                people.paced_by_capture |= analysis.is_some();
                // Every frame, with no detector look: the luma grid the motion check just read.
                let left_behind: Vec<Sighting> = detector
                    .latest_grid()
                    .map(|(grid, w)| scene.observe(grid, w, people.tracker.following(), now))
                    .unwrap_or_default()
                    .into_iter()
                    .map(|change| match change {
                        SceneChange::Left { id, bbox } => Sighting::Left {
                            source: ParcelSource::Scene,
                            id,
                            bbox,
                            confidence: None,
                        },
                        SceneChange::Removed { id } => Sighting::Removed {
                            source: ParcelSource::Scene,
                            id,
                        },
                    })
                    .collect();
                desk.take(SightingBatch {
                    sightings: left_behind,
                    jpeg: jpeg.clone(),
                    captured_at,
                    changed_fraction: observed,
                    classify_ms: 0,
                });
                if !people.due(now, analysis.is_some()) {
                    continue;
                }
                let Some(picture) =
                    detector_picture(analysis, raw.as_ref(), jpeg_bytes, captured_at)
                else {
                    continue;
                };
                people.last_check = Some(now);
                let detect_started = Instant::now();
                let objects = match locator.detect(&picture).await {
                    Ok(objects) => Some(objects),
                    Err(e) => {
                        tracing::warn!(camera = %cfg.camera_id, error = %e, "detector failed");
                        None
                    }
                };
                let detect_ms = detect_started.elapsed().as_millis() as u64;

                if let Some(objects) = &objects {
                    let persons: Vec<_> = objects
                        .iter()
                        .filter(|o| o.label == "person" && o.confidence >= min_classifier_conf)
                        .map(|o| (o.bbox, o.confidence))
                        .collect();
                    for change in people.tracker.update(&persons, now) {
                        match change {
                            TrackChange::Confirmed(id) => {
                                tracing::info!(camera = %cfg.camera_id, track = id, detect_ms, "person in view");
                            }
                            TrackChange::Lost(id) => {
                                people.faces.remove(&id);
                                tracing::info!(camera = %cfg.camera_id, track = id, "person out of view");
                            }
                        }
                    }
                    if people.tracker.confirmed().next().is_some() {
                        registry.note_person_in_view(&cfg.camera_id);
                    }
                    let candidates: Vec<_> = objects
                        .iter()
                        .filter(|o| o.label == PACKAGE && o.confidence >= min_classifier_conf)
                        .map(|o| (o.bbox, o.confidence))
                        .collect();
                    let person_boxes: Vec<_> = persons.iter().map(|(bbox, _)| *bbox).collect();
                    let sightings: Vec<Sighting> = people
                        .parcels
                        .update(&candidates, &person_boxes, now)
                        .into_iter()
                        .map(|change| match change {
                            ParcelChange::Left {
                                id,
                                bbox,
                                confidence,
                            } => Sighting::Left {
                                source: ParcelSource::Detector,
                                id,
                                bbox,
                                confidence: Some(confidence),
                            },
                            ParcelChange::Removed { id } => Sighting::Removed {
                                source: ParcelSource::Detector,
                                id,
                            },
                        })
                        .collect();
                    desk.take(SightingBatch {
                        sightings,
                        jpeg: jpeg.clone(),
                        captured_at,
                        changed_fraction: observed,
                        classify_ms: detect_ms,
                    });
                }

                // Each person: one event when they appear, another once their face is known.
                let due = people.faces_due(now);
                let face_rec = (!due.is_empty() && bus_cfg.face_detection_enabled)
                    .then(|| {
                        ready_face(
                            face_recognizer.as_deref(),
                            &cfg.camera_id,
                            &mut face_waiting_logged,
                        )
                    })
                    .flatten();
                let in_view = people.tracker.confirmed().count();
                // Recognition finds the frame's one best face, so it runs once a look and the
                // face goes to the person whose box holds it.
                let mut face_this_look: Option<FaceOutcome> = None;
                for id in due {
                    let Some(track) = people.tracker.get(id).cloned() else {
                        continue;
                    };
                    let face_started = Instant::now();
                    let face = match (&face_rec, jpeg_bytes) {
                        (Some(rec), Some(bytes)) => {
                            let found = match &face_this_look {
                                Some(found) => found.clone(),
                                None => {
                                    let found =
                                        identify_face(rec.as_ref(), bytes, &cfg.camera_id).await;
                                    face_this_look.insert(found).clone()
                                }
                            };
                            if face_belongs(&found, &track, in_view, bytes) {
                                found
                            } else {
                                FaceOutcome::default()
                            }
                        }
                        _ => FaceOutcome::default(),
                    };
                    let face_ms = face_started.elapsed().as_millis() as u64;
                    let first = !people.faces.contains_key(&id);
                    let known = face.profile.is_some();
                    let tries = people.faces.entry(id).or_insert(FaceTries {
                        tries: 0,
                        next_at: now,
                        done: false,
                        unchecked: face.detected && !face.unknown && !known,
                    });
                    let stranger = face.unknown && std::mem::take(&mut tries.unchecked);
                    tries.tries += 1;
                    tries.next_at = now + FACE_RETRY;
                    tries.done |= known || !bus_cfg.face_detection_enabled || jpeg_bytes.is_none();
                    if !(first || known || stranger) {
                        continue;
                    }
                    let draft = Draft {
                        event_type: "person".to_string(),
                        confidence: Some(track.confidence),
                        changed_fraction: observed,
                        face,
                        jpeg: jpeg_bytes,
                        captured_at,
                        classify_ms: detect_ms,
                        face_ms,
                        track: Some(id),
                        extra: Vec::new(),
                    };
                    if record(draft, storage.as_ref(), bus.as_ref(), registry, &cfg).await {
                        last_event = Some(Instant::now());
                    }
                }

                // While anyone is followed their events speak for whatever moved.
                let moved = people.pending_motion.take();
                if people.tracker.following() || in_cooldown {
                    continue;
                }
                let Some(changed_fraction) = moved else {
                    continue;
                };
                let (label, confidence) = objects
                    .as_deref()
                    .and_then(|o| best_label(o, min_classifier_conf))
                    .map(|(label, conf)| (label, Some(conf)))
                    .unwrap_or_else(|| motion_fallback(changed_fraction));
                (label, confidence, changed_fraction, detect_ms)
            }
            None => {
                let Some(changed_fraction) = observed else {
                    continue;
                };
                if in_cooldown {
                    continue;
                }

                // Optional enrichment: let the on-device model name what moved.
                let decoded: Option<Frame> = match (&classifier, &raw, jpeg_bytes) {
                    (Some(_), None, Some(bytes)) => decode_rgb(bytes, captured_at)
                        .map_err(|e| {
                            tracing::warn!(camera = %cfg.camera_id, error = %e, "candidate frame could not be decoded for the classifier");
                        })
                        .ok(),
                    _ => None,
                };
                let classify_started = Instant::now();
                let (event_type, confidence) = match (
                    &classifier,
                    raw.as_ref().or(decoded.as_ref()),
                ) {
                    (Some(c), Some(frame)) => match c.classify(frame).await {
                        Ok(dets) => dets
                            .into_iter()
                            .filter(|d| d.confidence >= min_classifier_conf)
                            .max_by(|a, b| a.confidence.total_cmp(&b.confidence))
                            .map(|d| (d.label, Some(d.confidence)))
                            .unwrap_or_else(|| motion_fallback(changed_fraction)),
                        Err(e) => {
                            tracing::warn!(camera = %cfg.camera_id, error = %e, "classifier failed; emitting motion");
                            motion_fallback(changed_fraction)
                        }
                    },
                    _ => motion_fallback(changed_fraction),
                };
                let classify_ms = classify_started.elapsed().as_millis() as u64;
                (event_type, confidence, changed_fraction, classify_ms)
            }
        };

        // Face detection and recognition enrichment on person or motion events.
        let face_started = Instant::now();
        let mut face = FaceOutcome::default();
        let should_check_face = bus_cfg.face_detection_enabled
            && (event_type == "person" || (bus_cfg.face_on_motion && event_type == "motion"));
        if should_check_face {
            if let Some(face_rec) = ready_face(
                face_recognizer.as_deref(),
                &cfg.camera_id,
                &mut face_waiting_logged,
            ) {
                match jpeg_bytes {
                    Some(bytes) => {
                        face = identify_face(face_rec.as_ref(), bytes, &cfg.camera_id).await;
                        if face.detected && event_type == "motion" {
                            event_type = "person".to_string();
                        }
                    }
                    None => {
                        tracing::warn!(camera = %cfg.camera_id, "no encoded frame for face recognition");
                    }
                }
            }
        }
        let face_ms = face_started.elapsed().as_millis() as u64;

        let draft = Draft {
            event_type,
            confidence,
            changed_fraction: Some(changed_fraction),
            face,
            jpeg: jpeg_bytes,
            captured_at,
            classify_ms,
            face_ms,
            track: None,
            extra: Vec::new(),
        };
        if record(draft, storage.as_ref(), bus.as_ref(), registry, &cfg).await {
            last_event = Some(Instant::now());
        }
    };
    desk.close().await;
    tracing::info!(camera = %cfg.camera_id, "vision pipeline stopped");
    ended
}

/// When this camera's newest stored event happened, so a restart keeps the cooldown it started.
async fn last_recorded_event(storage: &dyn CameraStorage, camera_id: &str) -> Option<Instant> {
    let events = storage.list_events(camera_id, 1).await.ok()?;
    let ago = (Utc::now() - events.first()?.created_at).to_std().ok()?;
    Instant::now().checked_sub(ago)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use async_trait::async_trait;
    use futures_lite_shim::collect_one_camera_event;
    use pond_core::shared::services::in_process_event_bus::InProcessEventBus;
    use pond_core::user_data::domain::vision::{Detection, JpegFrame};
    use pond_core::user_data::mocks::mock_sensor::MockCameraStorage;
    use std::collections::VecDeque;

    /// Deterministic frame source for tests.
    struct ScriptedFrameSource(VecDeque<CapturedFrame>);

    impl ScriptedFrameSource {
        fn raw(frames: VecDeque<Frame>) -> Self {
            Self(frames.into_iter().map(CapturedFrame::from).collect())
        }

        /// The same pictures as the camera's own JPEGs, with no decoded luma.
        fn jpeg(frames: VecDeque<Frame>) -> Self {
            Self(
                frames
                    .into_iter()
                    .map(|f| {
                        CapturedFrame::Jpeg(JpegFrame {
                            jpeg: Arc::new(crate::snapshot::frame_to_jpeg_bytes(&f).unwrap()),
                            luma: None,
                            analysis: None,
                            captured_at: f.captured_at,
                        })
                    })
                    .collect(),
            )
        }
    }

    #[async_trait]
    impl FrameSource for ScriptedFrameSource {
        async fn next_frame(&mut self) -> Result<Option<CapturedFrame>> {
            Ok(self.0.pop_front())
        }
    }

    /// Always sees a pet (above the confidence floor).
    struct PetClassifier;
    #[async_trait]
    impl VisionClassifier for PetClassifier {
        async fn classify(&self, _frame: &Frame) -> Result<Vec<Detection>> {
            Ok(vec![Detection {
                label: "pet".into(),
                confidence: 0.9,
            }])
        }
    }

    fn flat(luma: u8) -> Frame {
        Frame {
            width: 64,
            height: 36,
            rgb: vec![luma; Frame::expected_len(64, 36)],
            captured_at: Utc::now(),
        }
    }

    fn with_square(background: u8) -> Frame {
        let mut f = flat(background);
        for y in 0..18u32 {
            for x in 0..32u32 {
                let i = ((y * 64 + x) * 3) as usize;
                f.rgb[i] = 255;
                f.rgb[i + 1] = 255;
                f.rgb[i + 2] = 255;
            }
        }
        f
    }

    fn cfg() -> VisionPipelineConfig {
        VisionPipelineConfig {
            camera_id: "backyard-cam".into(),
            motion: MotionConfig::default(),
            min_event_interval: Some(Duration::from_secs(60)),
            ..VisionPipelineConfig::default()
        }
    }

    // Small helper module so the bus subscription read is bounded.
    mod futures_lite_shim {
        use super::*;
        use futures::StreamExt;
        use pond_core::shared::ports::event_bus::BusStream;

        pub async fn collect_one_camera_event(mut stream: BusStream) -> Option<CameraEvent> {
            match tokio::time::timeout(Duration::from_secs(2), stream.next()).await {
                Ok(Some(BusEvent::Camera(e))) => Some(e),
                _ => None,
            }
        }
    }

    #[tokio::test]
    async fn frame_motion_persists_publishes_and_matches_a_rule() {
        use pond_core::user_data::domain::schedule::{
            SensorTriggerSpec, TriggerAction, TriggerCondition, TriggerSource, TriggerSourceKind,
        };

        // Still, still, square appears (motion), square gone within the rate limit (suppressed).
        let frames = VecDeque::from(vec![flat(20), flat(20), with_square(20), flat(20)]);
        let storage = Arc::new(MockCameraStorage::new());
        let bus = Arc::new(InProcessEventBus::new());
        let subscription = bus.subscribe();

        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(frames),
            None,
            None,
            storage.clone(),
            bus.clone(),
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();

        // Persisted exactly once (rate limit swallowed the second change).
        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(stored.len(), 1, "one motion event persisted");
        assert_eq!(stored[0].event_type, "motion");
        assert!(stored[0].confidence.unwrap() > 0.0);

        // Published on the bus…
        let event = collect_one_camera_event(subscription)
            .await
            .expect("camera event on the bus");
        assert_eq!(event.camera_id, "backyard-cam");

        // …and an automation rule matches it.
        let rule = SensorTriggerSpec {
            source: TriggerSource {
                kind: TriggerSourceKind::Camera,
                device_id: Some("backyard-cam".into()),
                signal: Some("motion".into()),
            },
            condition: TriggerCondition::default(),
            actions: vec![TriggerAction::Notify {
                title: "Motion".into(),
                body: "Backyard camera motion".into(),
            }],
            cooldown_secs: 60,
        };
        let bus_event = BusEvent::Camera(event);
        let view = bus_event
            .trigger_view()
            .expect("a camera event is device-shaped");
        assert!(
            rule.matches(&view, chrono::NaiveTime::from_hms_opt(20, 0, 0).unwrap()),
            "the automation rule must match the on-device detection"
        );
    }

    #[tokio::test]
    async fn classifier_enriches_motion_into_labelled_event() {
        let frames = VecDeque::from(vec![flat(20), with_square(20)]);
        let storage = Arc::new(MockCameraStorage::new());
        let bus = Arc::new(InProcessEventBus::new());

        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(frames),
            Some(Arc::new(PetClassifier)),
            None,
            storage.clone(),
            bus,
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();

        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].event_type, "pet", "classifier label used");
        assert_eq!(stored[0].confidence, Some(0.9));
    }

    #[tokio::test]
    async fn motion_event_carries_a_snapshot_of_the_triggering_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let frames = VecDeque::from(vec![flat(20), with_square(20)]);
        let storage = Arc::new(MockCameraStorage::new());
        let bus = Arc::new(InProcessEventBus::new());
        let mut cfg = cfg();
        cfg.snapshots = Some(crate::snapshot::SnapshotConfig::new(
            tmp.path().to_path_buf(),
        ));

        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(frames),
            None,
            None,
            storage.clone(),
            bus,
            &LiveCameraRegistry::new(),
            cfg,
        )
        .await
        .unwrap();

        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(stored.len(), 1);
        let path = stored[0]
            .snapshot_path
            .as_deref()
            .expect("event must carry a snapshot path");
        assert!(
            std::path::Path::new(path).exists(),
            "snapshot file missing: {path}"
        );
    }

    #[tokio::test]
    async fn still_frames_emit_nothing() {
        let frames = VecDeque::from(vec![flat(20), flat(20), flat(20)]);
        let storage = Arc::new(MockCameraStorage::new());
        let bus = Arc::new(InProcessEventBus::new());

        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(frames),
            None,
            None,
            storage.clone(),
            bus,
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();

        assert!(storage
            .list_events("backyard-cam", 10)
            .await
            .unwrap()
            .is_empty());
    }

    struct PersonClassifier;

    #[async_trait]
    impl VisionClassifier for PersonClassifier {
        async fn classify(&self, _frame: &Frame) -> Result<Vec<Detection>> {
            Ok(vec![Detection {
                label: "person".into(),
                confidence: 0.95,
            }])
        }
    }

    struct MockPersonFaceRecognition {
        profile_id: String,
        confidence: f32,
    }

    #[async_trait]
    impl FaceRecognition for MockPersonFaceRecognition {
        async fn register_face(
            &self,
            _profile_id: &str,
            _image_bytes: &[u8],
            _bbox: Option<pond_core::user_data::domain::face_recognition::BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceEmbedding> {
            unimplemented!()
        }

        async fn identify_face(
            &self,
            _image_bytes: &[u8],
            _bbox: Option<pond_core::user_data::domain::face_recognition::BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceIdentification> {
            Ok(
                pond_core::user_data::domain::face_recognition::FaceIdentification::found(
                    self.profile_id.clone(),
                    self.confidence,
                ),
            )
        }

        async fn list_embeddings(
            &self,
            _profile_id: &str,
        ) -> Result<Vec<pond_core::user_data::domain::face_recognition::FaceEmbedding>> {
            Ok(vec![])
        }

        async fn delete_embeddings(&self, _profile_id: &str) -> Result<u64> {
            Ok(0)
        }

        async fn pairwise_similarities(
            &self,
        ) -> Result<Vec<pond_core::user_data::ports::face_recognition::PairwiseSimilarity>>
        {
            Ok(vec![])
        }

        fn match_threshold(&self) -> f32 {
            0.7
        }
    }

    #[tokio::test]
    async fn a_person_seen_while_face_models_download_is_kept_without_a_match() {
        let storage = Arc::new(MockCameraStorage::new());
        let slot = Arc::new(FaceRecognitionSlot::downloading());

        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(VecDeque::from(vec![flat(20), with_square(20)])),
            Some(Arc::new(PersonClassifier)),
            Some(slot.clone()),
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();

        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(
            stored.len(),
            1,
            "the event is not lost for want of a face model"
        );
        assert_eq!(stored[0].event_type, "person");
        let meta: serde_json::Value =
            serde_json::from_str(stored[0].metadata.as_ref().unwrap()).unwrap();
        assert_eq!(meta["face_detected"], false);
        assert!(meta.get("identified_profile").is_none());

        // The models land: the same slot, handed to the next run, now matches.
        slot.install(Arc::new(MockPersonFaceRecognition {
            profile_id: "jerry".to_string(),
            confidence: 0.88,
        }));
        let storage = Arc::new(MockCameraStorage::new());
        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(VecDeque::from(vec![flat(20), with_square(20)])),
            Some(Arc::new(PersonClassifier)),
            Some(slot),
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();
        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        let meta: serde_json::Value =
            serde_json::from_str(stored[0].metadata.as_ref().unwrap()).unwrap();
        assert_eq!(meta["identified_profile"], "jerry");
    }

    #[tokio::test]
    async fn person_classifier_identifies_face_and_emits_presence() {
        use futures::StreamExt;

        let frames = VecDeque::from(vec![flat(20), with_square(20)]);
        let storage = Arc::new(MockCameraStorage::new());
        let bus = Arc::new(InProcessEventBus::new());
        let mut subscription = bus.subscribe();

        let face_rec = Arc::new(MockPersonFaceRecognition {
            profile_id: "jerry".to_string(),
            confidence: 0.88,
        });

        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(frames),
            Some(Arc::new(PersonClassifier)),
            Some(Arc::new(FaceRecognitionSlot::ready(face_rec))),
            storage.clone(),
            bus,
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();

        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].event_type, "person");
        let meta: serde_json::Value =
            serde_json::from_str(stored[0].metadata.as_ref().unwrap()).unwrap();
        assert_eq!(meta["identified_profile"], "jerry");
        assert!((meta["face_confidence"].as_f64().unwrap() - 0.88).abs() < 1e-4);

        let mut got_camera = false;
        let mut got_presence = false;
        while let Ok(Some(ev)) =
            tokio::time::timeout(Duration::from_millis(500), subscription.next()).await
        {
            match ev {
                BusEvent::Camera(c) => {
                    assert_eq!(c.event_type, "person");
                    got_camera = true;
                }
                BusEvent::Presence(p) => {
                    assert_eq!(p.profile_id, "jerry");
                    assert_eq!(p.transition, PresenceTransition::Arrived);
                    assert_eq!(p.source, IdentificationSource::Face);
                    assert_eq!(p.confidence, Some(0.88));
                    got_presence = true;
                }
                _ => {}
            }
            if got_camera && got_presence {
                break;
            }
        }
        assert!(got_camera, "Camera event was not published");
        assert!(got_presence, "Presence event was not published");
    }

    /// A face recogniser that finds `profile_id`, or an unknown face when it is `None`.
    struct FixedFace(Option<&'static str>);

    #[async_trait]
    impl FaceRecognition for FixedFace {
        async fn register_face(
            &self,
            _profile_id: &str,
            _image_bytes: &[u8],
            _bbox: Option<pond_core::user_data::domain::face_recognition::BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceEmbedding> {
            unimplemented!()
        }

        async fn identify_face(
            &self,
            _image_bytes: &[u8],
            _bbox: Option<pond_core::user_data::domain::face_recognition::BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceIdentification> {
            use pond_core::user_data::domain::face_recognition::FaceIdentification;
            Ok(match self.0 {
                Some(id) => FaceIdentification::found(id.to_string(), 0.9),
                None => FaceIdentification {
                    identified: false,
                    profile_id: None,
                    confidence: Some(0.2),
                },
            })
        }

        async fn list_embeddings(
            &self,
            _profile_id: &str,
        ) -> Result<Vec<pond_core::user_data::domain::face_recognition::FaceEmbedding>> {
            Ok(vec![])
        }

        async fn delete_embeddings(&self, _profile_id: &str) -> Result<u64> {
            Ok(0)
        }

        async fn pairwise_similarities(
            &self,
        ) -> Result<Vec<pond_core::user_data::ports::face_recognition::PairwiseSimilarity>>
        {
            Ok(vec![])
        }

        fn match_threshold(&self) -> f32 {
            0.7
        }
    }

    fn registry_with(types: &[&str], cooldown_secs: u64) -> LiveCameraRegistry {
        let registry = LiveCameraRegistry::new();
        registry.sync_settings(&pond_core::user_data::domain::settings::Settings {
            vision_event_types: types.iter().map(|t| t.to_string()).collect(),
            vision_event_cooldown_secs: cooldown_secs,
            ..Default::default()
        });
        registry
    }

    /// Two motion detections: the square appears, then goes.
    fn two_motions() -> VecDeque<Frame> {
        VecDeque::from(vec![flat(20), with_square(20), flat(20)])
    }

    async fn run(
        frames: VecDeque<Frame>,
        classifier: Option<Arc<dyn VisionClassifier>>,
        face: Option<Arc<dyn FaceRecognition>>,
        registry: &LiveCameraRegistry,
        cfg: VisionPipelineConfig,
    ) -> Vec<CameraEvent> {
        let storage = Arc::new(MockCameraStorage::new());
        run_vision_pipeline(
            &mut ScriptedFrameSource::raw(frames),
            classifier,
            face.map(|f| Arc::new(FaceRecognitionSlot::ready(f))),
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            registry,
            cfg.clone(),
        )
        .await
        .unwrap();
        storage.list_events(&cfg.camera_id, 10).await.unwrap()
    }

    #[tokio::test]
    async fn without_an_override_the_cooldown_is_the_live_setting() {
        let mut cfg = cfg();
        cfg.min_event_interval = None;

        let long = run(
            two_motions(),
            None,
            None,
            &registry_with(&[], 3600),
            cfg.clone(),
        )
        .await;
        assert_eq!(
            long.len(),
            1,
            "a one-hour cooldown swallows the second motion"
        );

        cfg.min_event_interval = Some(Duration::ZERO);
        let overridden = run(two_motions(), None, None, &registry_with(&[], 3600), cfg).await;
        assert_eq!(
            overridden.len(),
            2,
            "an explicit interval wins over the setting, whatever its value"
        );
    }

    #[tokio::test]
    async fn the_default_interval_is_ten_seconds_from_the_setting_not_a_sentinel() {
        // The default config has no override; the setting's default is the ten seconds.
        assert_eq!(VisionPipelineConfig::default().min_event_interval, None);
        let cfg = VisionPipelineConfig {
            camera_id: "backyard-cam".into(),
            min_event_interval: Some(Duration::from_secs(10)),
            ..VisionPipelineConfig::default()
        };
        let events = run(two_motions(), None, None, &registry_with(&[], 1), cfg).await;
        assert_eq!(
            events.len(),
            1,
            "an explicit 10 s is honoured, not read as unset"
        );
    }

    #[tokio::test]
    async fn enabling_only_face_recognized_keeps_a_recognised_person() {
        let registry = registry_with(&["face_recognized"], 10);
        let events = run(
            two_motions(),
            Some(Arc::new(PersonClassifier)),
            Some(Arc::new(FixedFace(Some("jerry")))),
            &registry,
            cfg(),
        )
        .await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, "person");
        let meta: serde_json::Value =
            serde_json::from_str(events[0].metadata.as_deref().unwrap()).unwrap();
        assert_eq!(meta["identified_profile"], "jerry");
    }

    #[tokio::test]
    async fn enabling_only_face_unknown_keeps_a_stranger_and_drops_a_household_member() {
        let registry = registry_with(&["face_unknown"], 10);
        let stranger = run(
            two_motions(),
            Some(Arc::new(PersonClassifier)),
            Some(Arc::new(FixedFace(None))),
            &registry,
            cfg(),
        )
        .await;
        assert_eq!(stranger.len(), 1);
        let meta: serde_json::Value =
            serde_json::from_str(stranger[0].metadata.as_deref().unwrap()).unwrap();
        assert_eq!(meta["face_unknown"], true);

        let member = run(
            two_motions(),
            Some(Arc::new(PersonClassifier)),
            Some(Arc::new(FixedFace(Some("jerry")))),
            &registry,
            cfg(),
        )
        .await;
        assert!(member.is_empty(), "a recognised face is not face_unknown");
    }

    #[tokio::test]
    async fn a_filtered_out_event_writes_no_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = cfg();
        cfg.snapshots = Some(crate::snapshot::SnapshotConfig::new(
            tmp.path().to_path_buf(),
        ));
        let events = run(
            two_motions(),
            Some(Arc::new(PetClassifier)),
            None,
            &registry_with(&["person"], 10),
            cfg,
        )
        .await;
        assert!(events.is_empty(), "pet is not an enabled type");
        let written = std::fs::read_dir(tmp.path())
            .map(|d| d.count())
            .unwrap_or(0);
        assert_eq!(
            written, 0,
            "a dropped event must not write or prune snapshots"
        );
    }

    #[tokio::test]
    async fn the_classifier_floor_follows_the_live_setting() {
        // PetClassifier answers 0.9: a 0.95 floor turns it back into plain motion.
        let registry = LiveCameraRegistry::new();
        registry.sync_settings(&pond_core::user_data::domain::settings::Settings {
            vision_classifier_confidence: 0.95,
            ..Default::default()
        });
        let events = run(
            VecDeque::from(vec![flat(20), with_square(20)]),
            Some(Arc::new(PetClassifier)),
            None,
            &registry,
            cfg(),
        )
        .await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, "motion");
    }

    /// Records what the classifier was shown.
    struct SeenClassifier(std::sync::Mutex<Vec<(u32, u32)>>);

    #[async_trait]
    impl VisionClassifier for SeenClassifier {
        async fn classify(&self, frame: &Frame) -> Result<Vec<Detection>> {
            self.0.lock().unwrap().push((frame.width, frame.height));
            Ok(vec![Detection {
                label: "pet".into(),
                confidence: 0.9,
            }])
        }
    }

    #[tokio::test]
    async fn camera_jpegs_feed_the_live_view_and_snapshots_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = cfg();
        cfg.snapshots = Some(crate::snapshot::SnapshotConfig::new(
            tmp.path().to_path_buf(),
        ));
        let mut source = ScriptedFrameSource::jpeg(VecDeque::from(vec![flat(20), with_square(20)]));
        let CapturedFrame::Jpeg(last) = source.0.back().unwrap().clone() else {
            unreachable!()
        };
        let classifier = Arc::new(SeenClassifier(Default::default()));
        let storage = Arc::new(MockCameraStorage::new());
        let registry = LiveCameraRegistry::new();

        run_vision_pipeline(
            &mut source,
            Some(classifier.clone()),
            None,
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            &registry,
            cfg,
        )
        .await
        .unwrap();

        assert_eq!(
            registry.get_latest_frame("backyard-cam").as_deref(),
            Some(last.jpeg.as_slice()),
            "the live view carries the camera's bytes, not a re-encode"
        );
        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(stored.len(), 1, "motion found by decoding the jpeg");
        assert_eq!(stored[0].event_type, "pet");
        let snapshot = std::fs::read(stored[0].snapshot_path.as_deref().unwrap()).unwrap();
        assert_eq!(
            snapshot, *last.jpeg,
            "the snapshot is the camera's own jpeg"
        );
        assert_eq!(
            *classifier.0.lock().unwrap(),
            vec![(64, 36)],
            "only the one candidate is decoded, at full size"
        );
    }

    #[tokio::test]
    async fn a_decoded_luma_picture_is_used_instead_of_decoding_the_jpeg() {
        // The JPEG is garbage: only the luma that came with it can show the motion.
        let luma = |v: u8, square: bool| {
            let mut pixels = vec![v; 64 * 36];
            if square {
                for y in 0..18 {
                    pixels[y * 64..y * 64 + 32].fill(255);
                }
            }
            pond_core::user_data::domain::vision::LumaPlane {
                width: 64,
                height: 36,
                pixels,
            }
        };
        let frames = [luma(20, false), luma(20, true)]
            .into_iter()
            .map(|l| {
                CapturedFrame::Jpeg(JpegFrame {
                    jpeg: Arc::new(b"not a jpeg".to_vec()),
                    luma: Some(l),
                    analysis: None,
                    captured_at: Utc::now(),
                })
            })
            .collect();
        let storage = Arc::new(MockCameraStorage::new());
        run_vision_pipeline(
            &mut ScriptedFrameSource(frames),
            None,
            None,
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await
        .unwrap();
        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(
            stored[0].event_type, "motion",
            "an undecodable candidate stays motion"
        );
    }

    #[tokio::test]
    async fn a_restarted_pipeline_keeps_the_cooldown_the_last_event_started() {
        let storage = Arc::new(MockCameraStorage::new());
        for _ in 0..2 {
            run_vision_pipeline(
                &mut ScriptedFrameSource::raw(VecDeque::from(vec![flat(20), with_square(20)])),
                None,
                None,
                storage.clone(),
                Arc::new(InProcessEventBus::new()),
                &LiveCameraRegistry::new(),
                cfg(),
            )
            .await
            .unwrap();
        }
        let stored = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(
            stored.len(),
            1,
            "the second run starts inside the first event's cooldown"
        );
    }

    #[tokio::test]
    async fn a_failed_frame_read_is_reported_as_the_reason_the_pipeline_ended() {
        struct Broken;
        #[async_trait]
        impl FrameSource for Broken {
            async fn next_frame(&mut self) -> Result<Option<CapturedFrame>> {
                anyhow::bail!("ffmpeg exited")
            }
        }
        let ended = run_vision_pipeline(
            &mut Broken,
            None,
            None,
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            &LiveCameraRegistry::new(),
            cfg(),
        )
        .await;
        assert!(ended.unwrap_err().to_string().contains("ffmpeg exited"));
    }

    /// Finds the same objects in every picture it is shown, and keeps each picture's size.
    struct Locator {
        objects: Vec<DetectedObject>,
        pictures: std::sync::Mutex<Vec<(u32, u32)>>,
        classified: std::sync::atomic::AtomicUsize,
    }

    impl Locator {
        fn seeing(objects: &[(&str, f32)]) -> Arc<Self> {
            let objects = objects
                .iter()
                .map(|&(label, x)| DetectedObject {
                    label: label.into(),
                    confidence: 0.9,
                    bbox: pond_core::user_data::domain::vision::FractionBox {
                        x,
                        y: 0.2,
                        w: 0.2,
                        h: 0.6,
                    },
                })
                .collect();
            Arc::new(Self {
                objects,
                pictures: Default::default(),
                classified: Default::default(),
            })
        }
    }

    #[async_trait]
    impl VisionClassifier for Locator {
        async fn classify(&self, _frame: &Frame) -> Result<Vec<Detection>> {
            self.classified
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(Vec::new())
        }

        fn locates(&self) -> bool {
            true
        }

        async fn detect(&self, frame: &Frame) -> Result<Vec<DetectedObject>> {
            self.pictures
                .lock()
                .unwrap()
                .push((frame.width, frame.height));
            Ok(self.objects.clone())
        }
    }

    /// The detector's own picture, smaller than the camera's so a test can tell them apart.
    fn analysis_picture() -> Frame {
        Frame {
            width: 32,
            height: 18,
            rgb: vec![20; Frame::expected_len(32, 18)],
            captured_at: Utc::now(),
        }
    }

    /// Camera JPEGs as the Jetson capture sends them; `with_picture` says which carry the
    /// detector's picture, and `wait` holds a frame back that long.
    struct HardwareFrames(VecDeque<(Duration, CapturedFrame)>);

    impl HardwareFrames {
        fn new(frames: Vec<(Frame, bool, Duration)>) -> Self {
            Self(
                frames
                    .into_iter()
                    .map(|(f, with_picture, wait)| {
                        let frame = CapturedFrame::Jpeg(JpegFrame {
                            jpeg: Arc::new(crate::snapshot::frame_to_jpeg_bytes(&f).unwrap()),
                            luma: None,
                            analysis: with_picture.then(analysis_picture),
                            captured_at: f.captured_at,
                        });
                        (wait, frame)
                    })
                    .collect(),
            )
        }

        /// Still, then something appears and stays for `stay` frames, each with a picture.
        fn someone_arrives(stay: usize) -> Self {
            let mut frames = vec![(flat(20), true, Duration::ZERO)];
            frames.extend((0..stay).map(|_| (with_square(20), true, Duration::ZERO)));
            Self::new(frames)
        }
    }

    #[async_trait]
    impl FrameSource for HardwareFrames {
        async fn next_frame(&mut self) -> Result<Option<CapturedFrame>> {
            let Some((wait, frame)) = self.0.pop_front() else {
                return Ok(None);
            };
            tokio::time::sleep(wait).await;
            Ok(Some(frame))
        }
    }

    /// An unknown face until call `known_from`, then the household's `jerry`.
    struct FaceAfter {
        known_from: usize,
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl FaceRecognition for FaceAfter {
        async fn register_face(
            &self,
            _profile_id: &str,
            _image_bytes: &[u8],
            _bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceEmbedding> {
            unimplemented!()
        }

        async fn identify_face(
            &self,
            _image_bytes: &[u8],
            _bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceIdentification> {
            use pond_core::user_data::domain::face_recognition::FaceIdentification;
            let call = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Ok(if call >= self.known_from {
                FaceIdentification::found("jerry".into(), 0.9)
            } else {
                FaceIdentification {
                    identified: false,
                    profile_id: None,
                    confidence: Some(0.2),
                }
            })
        }

        async fn list_embeddings(
            &self,
            _profile_id: &str,
        ) -> Result<Vec<pond_core::user_data::domain::face_recognition::FaceEmbedding>> {
            Ok(vec![])
        }

        async fn delete_embeddings(&self, _profile_id: &str) -> Result<u64> {
            Ok(0)
        }

        async fn pairwise_similarities(
            &self,
        ) -> Result<Vec<pond_core::user_data::ports::face_recognition::PairwiseSimilarity>>
        {
            Ok(vec![])
        }

        fn match_threshold(&self) -> f32 {
            0.7
        }
    }

    /// Answers every frame with the same diagnostics, as the SQLite recogniser does.
    struct Diagnosed(pond_core::user_data::ports::face_recognition::FaceIdentificationDetails);

    #[async_trait]
    impl FaceRecognition for Diagnosed {
        async fn register_face(
            &self,
            _profile_id: &str,
            _image_bytes: &[u8],
            _bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceEmbedding> {
            unimplemented!()
        }

        async fn identify_face(
            &self,
            _image_bytes: &[u8],
            _bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceIdentification> {
            Ok(self.0.identification.clone())
        }

        async fn identify_with_diagnostics(
            &self,
            _image_bytes: &[u8],
            _bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::ports::face_recognition::FaceIdentificationDetails>
        {
            Ok(self.0.clone())
        }

        async fn list_embeddings(
            &self,
            _profile_id: &str,
        ) -> Result<Vec<pond_core::user_data::domain::face_recognition::FaceEmbedding>> {
            Ok(vec![])
        }

        async fn delete_embeddings(&self, _profile_id: &str) -> Result<u64> {
            Ok(0)
        }

        async fn pairwise_similarities(
            &self,
        ) -> Result<Vec<pond_core::user_data::ports::face_recognition::PairwiseSimilarity>>
        {
            Ok(vec![])
        }

        fn match_threshold(&self) -> f32 {
            0.7
        }
    }

    fn seen_face(
        embedding: Option<Vec<f32>>,
        identification: pond_core::user_data::domain::face_recognition::FaceIdentification,
    ) -> Diagnosed {
        Diagnosed(
            pond_core::user_data::ports::face_recognition::FaceIdentificationDetails {
                identification,
                landmarks: None,
                embedding,
                bbox: Some(BoundingBox {
                    x: 120,
                    y: 60,
                    width: 80,
                    height: 100,
                }),
            },
        )
    }

    #[tokio::test]
    async fn a_face_too_blurry_to_check_is_seen_but_not_a_stranger() {
        use pond_core::user_data::domain::face_recognition::FaceIdentification;
        let blurry = seen_face(None, FaceIdentification::no_face());
        let outcome = identify_face(&blurry, b"jpeg", "camera-1").await;
        assert!(outcome.detected, "a face was there");
        assert!(
            !outcome.unknown,
            "it was never compared, so it is nobody's stranger"
        );
        assert!(outcome.profile.is_none());
    }

    #[tokio::test]
    async fn a_checked_face_that_matches_nobody_is_a_stranger() {
        use pond_core::user_data::domain::face_recognition::FaceIdentification;
        let stranger = seen_face(
            Some(vec![0.1; 4]),
            FaceIdentification {
                identified: false,
                profile_id: None,
                confidence: Some(0.2),
            },
        );
        let outcome = identify_face(&stranger, b"jpeg", "camera-1").await;
        assert!(outcome.detected && outcome.unknown);
        assert_eq!(outcome.confidence, Some(0.2));
    }

    /// No cooldown, so only the tracking can be what holds events back.
    fn no_cooldown() -> VisionPipelineConfig {
        VisionPipelineConfig {
            min_event_interval: Some(Duration::ZERO),
            ..cfg()
        }
    }

    async fn follow(
        mut source: HardwareFrames,
        locator: Arc<Locator>,
        face: Option<Arc<dyn FaceRecognition>>,
    ) -> Vec<(CameraEvent, serde_json::Value)> {
        let storage = Arc::new(MockCameraStorage::new());
        let registry = LiveCameraRegistry::new();
        registry.sync_settings(&pond_core::user_data::domain::settings::Settings {
            vision_event_types: vec!["person".into(), "pet".into(), "motion".into()],
            ..Default::default()
        });
        run_vision_pipeline(
            &mut source,
            Some(locator),
            face.map(|f| Arc::new(FaceRecognitionSlot::ready(f))),
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            &registry,
            no_cooldown(),
        )
        .await
        .unwrap();
        let mut events = storage.list_events("backyard-cam", 100).await.unwrap();
        events.sort_by_key(|e| e.id);
        events
            .into_iter()
            .map(|e| {
                let meta = serde_json::from_str(e.metadata.as_deref().unwrap()).unwrap();
                (e, meta)
            })
            .collect()
    }

    #[tokio::test]
    async fn a_person_who_stays_in_view_is_one_event_and_one_face_try() {
        let face = Arc::new(FaceAfter {
            known_from: 1,
            calls: Default::default(),
        });
        let locator = Locator::seeing(&[("person", 0.1)]);
        let events = follow(
            HardwareFrames::someone_arrives(8),
            locator.clone(),
            Some(face.clone()),
        )
        .await;

        assert_eq!(
            events.len(),
            1,
            "one event however long they stay: {events:?}"
        );
        let (event, meta) = &events[0];
        assert_eq!(event.event_type, "person");
        assert_eq!(meta["track_id"], 1);
        assert_eq!(meta["identified_profile"], "jerry");
        assert_eq!(
            face.calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "a known face is matched once per person"
        );
        assert!(
            locator.pictures.lock().unwrap().len() >= 7,
            "the detector keeps looking while they are in view"
        );
    }

    #[tokio::test]
    async fn an_unknown_face_is_tried_again_and_announced_once_it_is_known() {
        let face = Arc::new(FaceAfter {
            known_from: 2,
            calls: Default::default(),
        });
        let later = FACE_RETRY + Duration::from_millis(100);
        let source = HardwareFrames::new(vec![
            (flat(20), true, Duration::ZERO),
            (with_square(20), true, Duration::ZERO),
            (with_square(20), true, Duration::ZERO),
            (with_square(20), true, Duration::ZERO),
            (with_square(20), true, later),
            (with_square(20), true, Duration::ZERO),
        ]);
        let events = follow(
            source,
            Locator::seeing(&[("person", 0.1)]),
            Some(face.clone()),
        )
        .await;

        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(
            events[0].1["face_unknown"], true,
            "announced at once, face unknown"
        );
        assert_eq!(events[1].1["identified_profile"], "jerry");
        assert_eq!(
            events[0].1["track_id"], events[1].1["track_id"],
            "the same person"
        );
        assert_eq!(face.calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// Too blurred to compare at first, then sharp and nobody's.
    struct BlurredThenSharp {
        calls: std::sync::atomic::AtomicU32,
        blurred: Diagnosed,
        sharp: Diagnosed,
    }

    #[async_trait]
    impl FaceRecognition for BlurredThenSharp {
        async fn register_face(
            &self,
            profile_id: &str,
            image_bytes: &[u8],
            bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceEmbedding> {
            self.sharp
                .register_face(profile_id, image_bytes, bbox)
                .await
        }

        async fn identify_face(
            &self,
            image_bytes: &[u8],
            bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::domain::face_recognition::FaceIdentification> {
            self.sharp.identify_face(image_bytes, bbox).await
        }

        async fn identify_with_diagnostics(
            &self,
            image_bytes: &[u8],
            bbox: Option<BoundingBox>,
        ) -> Result<pond_core::user_data::ports::face_recognition::FaceIdentificationDetails>
        {
            let look = self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let face = if look == 0 {
                &self.blurred
            } else {
                &self.sharp
            };
            face.identify_with_diagnostics(image_bytes, bbox).await
        }

        async fn list_embeddings(
            &self,
            profile_id: &str,
        ) -> Result<Vec<pond_core::user_data::domain::face_recognition::FaceEmbedding>> {
            self.sharp.list_embeddings(profile_id).await
        }

        async fn delete_embeddings(&self, profile_id: &str) -> Result<u64> {
            self.sharp.delete_embeddings(profile_id).await
        }

        async fn pairwise_similarities(
            &self,
        ) -> Result<Vec<pond_core::user_data::ports::face_recognition::PairwiseSimilarity>>
        {
            self.sharp.pairwise_similarities().await
        }

        fn match_threshold(&self) -> f32 {
            self.sharp.match_threshold()
        }
    }

    #[tokio::test]
    async fn a_stranger_first_seen_blurred_is_told_once_their_face_is_sharp() {
        use pond_core::user_data::domain::face_recognition::FaceIdentification;
        let face = Arc::new(BlurredThenSharp {
            calls: Default::default(),
            blurred: seen_face(None, FaceIdentification::no_face()),
            sharp: seen_face(
                Some(vec![0.1; 4]),
                FaceIdentification {
                    identified: false,
                    profile_id: None,
                    confidence: Some(0.2),
                },
            ),
        });
        let later = FACE_RETRY + Duration::from_millis(100);
        let source = HardwareFrames::new(vec![
            (flat(20), true, Duration::ZERO),
            (with_square(20), true, Duration::ZERO),
            (with_square(20), true, Duration::ZERO),
            (with_square(20), true, Duration::ZERO),
            (with_square(20), true, later),
            (with_square(20), true, later),
        ]);
        let events = follow(
            source,
            Locator::seeing(&[("person", 0.1)]),
            Some(face.clone()),
        )
        .await;

        assert_eq!(face.calls.load(std::sync::atomic::Ordering::SeqCst), 3);
        assert_eq!(
            events.len(),
            2,
            "one event a stranger, not a look: {events:?}"
        );
        assert_eq!(events[0].1["face_unknown"], false);
        assert_eq!(events[1].1["face_unknown"], true);
        assert_eq!(events[0].1["track_id"], events[1].1["track_id"]);
    }

    /// Runs `seeing` over someone arriving and says when the registry last had a person in view.
    async fn person_seen_after(seeing: &[(&str, f32)]) -> Option<std::time::Instant> {
        let registry = LiveCameraRegistry::new();
        run_vision_pipeline(
            &mut HardwareFrames::someone_arrives(4),
            Some(Locator::seeing(seeing)),
            None,
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            &registry,
            no_cooldown(),
        )
        .await
        .unwrap();
        registry.person_seen_at("backyard-cam")
    }

    #[tokio::test]
    async fn a_person_in_view_is_noted_on_every_pass_for_the_doorstep_ear() {
        assert!(person_seen_after(&[("person", 0.1)]).await.is_some());
        assert!(person_seen_after(&[]).await.is_none());
    }

    #[tokio::test]
    async fn two_people_in_view_are_two_events() {
        let events = follow(
            HardwareFrames::someone_arrives(4),
            Locator::seeing(&[("person", 0.05), ("person", 0.7)]),
            None,
        )
        .await;
        let tracks: Vec<_> = events.iter().map(|(_, m)| m["track_id"].clone()).collect();
        assert_eq!(tracks, vec![serde_json::json!(1), serde_json::json!(2)]);
    }

    #[tokio::test]
    async fn a_person_too_small_for_a_motion_event_still_sets_the_detector_looking() {
        let storage = Arc::new(MockCameraStorage::new());
        let mut cfg = no_cooldown();
        cfg.motion.changed_fraction = 0.9;
        run_vision_pipeline(
            &mut HardwareFrames::someone_arrives(3),
            Some(Locator::seeing(&[("person", 0.1)])),
            None,
            storage.clone(),
            Arc::new(InProcessEventBus::new()),
            &LiveCameraRegistry::new(),
            cfg,
        )
        .await
        .unwrap();
        let events = storage.list_events("backyard-cam", 10).await.unwrap();
        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].event_type, "person");
    }

    #[tokio::test]
    async fn two_people_seen_at_once_cost_one_face_match() {
        let face = Arc::new(FaceAfter {
            known_from: 99,
            calls: Default::default(),
        });
        let events = follow(
            HardwareFrames::someone_arrives(3),
            Locator::seeing(&[("person", 0.05), ("person", 0.7)]),
            Some(face.clone()),
        )
        .await;
        assert_eq!(events.len(), 2, "{events:?}");
        assert_eq!(face.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn motion_without_people_is_named_by_the_detectors_look() {
        let locator = Locator::seeing(&[("pet", 0.4)]);
        let events = follow(HardwareFrames::someone_arrives(1), locator.clone(), None).await;

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0.event_type, "pet");
        assert!(events[0].1.get("track_id").is_none());
        assert_eq!(
            locator.classified.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no second model run to name it"
        );
    }

    #[tokio::test]
    async fn a_bag_seen_on_one_look_is_motion_never_a_package() {
        // The detector's `package` is a backpack, handbag or suitcase; on one look it may be
        // carried past, so only a parcel that stays is announced.
        let locator = Locator::seeing(&[("package", 0.9)]);
        let events = follow(HardwareFrames::someone_arrives(1), locator, None).await;

        assert_eq!(events.len(), 1, "{events:?}");
        assert_eq!(events[0].0.event_type, "motion");
        assert!(events[0].1.get("parcel_id").is_none());
    }

    #[tokio::test]
    async fn the_detector_only_reads_the_capture_s_own_pictures() {
        // The picture rides on every other frame, as the 5 fps branch does under a faster camera.
        let mut frames = vec![(flat(20), true, Duration::ZERO)];
        frames.extend((0..8).map(|i| (with_square(20), i % 2 == 0, Duration::ZERO)));
        let locator = Locator::seeing(&[("person", 0.1)]);
        follow(HardwareFrames::new(frames), locator.clone(), None).await;

        let pictures = locator.pictures.lock().unwrap().clone();
        assert_eq!(pictures.len(), 4, "one look per picture: {pictures:?}");
        assert!(
            pictures.iter().all(|&size| size == (32, 18)),
            "never a CPU decode of the camera's JPEG: {pictures:?}"
        );
    }

    mod announcing {
        use super::*;
        use pond_core::user_data::mocks::mock_parcel_judge::FixedParcelJudge;

        fn place(x: f32) -> FractionBox {
            FractionBox {
                x,
                y: 0.7,
                w: 0.1,
                h: 0.1,
            }
        }

        fn left(source: ParcelSource, id: u64, x: f32) -> Sighting {
            Sighting::Left {
                source,
                id,
                bbox: place(x),
                confidence: None,
            }
        }

        struct Stage {
            storage: Arc<MockCameraStorage>,
            registry: LiveCameraRegistry,
            cfg: VisionPipelineConfig,
            announced: Vec<Announced>,
            /// When the frames are taken. The registry's default settings name no home, so
            /// daylight is 06:00 to 19:00 UTC: a fixed morning keeps the tests off the clock.
            at: DateTime<Utc>,
        }

        const MORNING: &str = "2026-12-17T10:00:00Z";
        const NIGHT: &str = "2026-12-17T23:00:00Z";

        fn utc(rfc3339: &str) -> DateTime<Utc> {
            DateTime::parse_from_rfc3339(rfc3339)
                .unwrap()
                .with_timezone(&Utc)
        }

        impl Stage {
            fn new(judge: Option<Arc<FixedParcelJudge>>) -> Self {
                Self {
                    storage: Arc::new(MockCameraStorage::new()),
                    registry: LiveCameraRegistry::new(),
                    cfg: VisionPipelineConfig {
                        camera_id: "door".into(),
                        parcel_judge: judge.map(|j| j as Arc<dyn ParcelJudge>),
                        ..VisionPipelineConfig::default()
                    },
                    announced: Vec::new(),
                    at: utc(MORNING),
                }
            }

            async fn see(&mut self, sightings: Vec<Sighting>) -> bool {
                let at = FrameAt {
                    jpeg: Some(b"jpeg".as_slice()),
                    captured_at: self.at,
                    changed_fraction: None,
                    classify_ms: 0,
                };
                let bus = InProcessEventBus::new();
                announce_sightings(
                    sightings,
                    &mut self.announced,
                    at,
                    self.storage.as_ref(),
                    &bus,
                    &self.registry,
                    &self.cfg,
                )
                .await
            }

            async fn events(&self) -> Vec<(String, serde_json::Value)> {
                let mut events = self.storage.list_events("door", 100).await.unwrap();
                events.sort_by_key(|e| e.id);
                events
                    .into_iter()
                    .map(|e| {
                        (
                            e.event_type,
                            serde_json::from_str(e.metadata.as_deref().unwrap()).unwrap(),
                        )
                    })
                    .collect()
            }
        }

        #[tokio::test]
        async fn after_dark_a_parcel_is_neither_announced_nor_reported_taken() {
            let judge = Arc::new(FixedParcelJudge::new(ParcelVerdict::Parcel("a box".into())));
            let mut stage = Stage::new(Some(judge.clone()));
            assert!(
                stage.see(vec![left(ParcelSource::Scene, 1, 0.5)]).await,
                "by day"
            );
            stage.at = utc(NIGHT);
            assert!(!stage.see(vec![left(ParcelSource::Scene, 2, 0.5)]).await);
            assert_eq!(
                judge.looked(),
                1,
                "a night sighting is not even shown to the picture model"
            );
            assert!(
                !stage
                    .see(vec![Sighting::Removed {
                        source: ParcelSource::Scene,
                        id: 1,
                    }])
                    .await
            );
            assert!(
                stage.announced.is_empty(),
                "the morning's parcel is forgotten once gone"
            );
            let kinds: Vec<String> = stage.events().await.into_iter().map(|(k, _)| k).collect();
            assert_eq!(kinds, vec!["package"], "only the morning's arrival");
        }

        /// Answers only once it is let go.
        struct HeldJudge(tokio::sync::Semaphore);

        #[async_trait]
        impl ParcelJudge for HeldJudge {
            async fn judge(&self, _jpeg: &[u8], _region: FractionBox) -> ParcelVerdict {
                self.0.acquire().await.unwrap().forget();
                ParcelVerdict::Parcel("a box".into())
            }
        }

        #[tokio::test]
        async fn the_desk_takes_sightings_while_the_picture_model_is_still_looking() {
            let judge = Arc::new(HeldJudge(tokio::sync::Semaphore::new(0)));
            let stage = Stage::new(None);
            let desk = ParcelDesk::open(
                stage.storage.clone(),
                Arc::new(InProcessEventBus::new()),
                stage.registry.clone(),
                VisionPipelineConfig {
                    parcel_judge: Some(judge.clone()),
                    ..stage.cfg.clone()
                },
            );
            let batch = |sighting| SightingBatch {
                sightings: vec![sighting],
                jpeg: Some(Arc::new(b"jpeg".to_vec())),
                captured_at: stage.at,
                changed_fraction: None,
                classify_ms: 0,
            };
            desk.take(batch(left(ParcelSource::Scene, 1, 0.5)));
            desk.take(batch(Sighting::Removed {
                source: ParcelSource::Scene,
                id: 1,
            }));
            tokio::task::yield_now().await;
            assert!(stage.events().await.is_empty());
            assert!(desk.recorded_at().is_none());

            judge.0.add_permits(1);
            desk.close().await;
            let kinds: Vec<String> = stage.events().await.into_iter().map(|(k, _)| k).collect();
            assert_eq!(kinds, vec!["package", "package_removed"], "in order");
        }

        #[tokio::test]
        async fn a_candidate_the_picture_model_turns_down_is_never_announced() {
            let judge = Arc::new(FixedParcelJudge::new(ParcelVerdict::NotAParcel(
                "a chair".into(),
            )));
            let mut stage = Stage::new(Some(judge.clone()));
            assert!(!stage.see(vec![left(ParcelSource::Scene, 1, 0.5)]).await);
            assert!(stage.events().await.is_empty());
            assert_eq!(judge.looked(), 1);
        }

        #[tokio::test]
        async fn a_confirmed_parcel_is_announced_once_whichever_watcher_sees_it_again() {
            let judge = Arc::new(FixedParcelJudge::new(ParcelVerdict::Parcel(
                "a brown box".into(),
            )));
            let mut stage = Stage::new(Some(judge.clone()));
            assert!(stage.see(vec![left(ParcelSource::Scene, 1, 0.5)]).await);
            assert!(!stage.see(vec![left(ParcelSource::Detector, 7, 0.52)]).await);
            let events = stage.events().await;
            assert_eq!(events.len(), 1, "{events:?}");
            let (kind, meta) = &events[0];
            assert_eq!(kind, "package");
            assert_eq!(meta["parcel_source"], "scene");
            assert_eq!(meta["confirmed"], true);
            assert_eq!(meta["judge_reason"], "a brown box");
            assert_eq!(
                judge.looked(),
                1,
                "the second sighting needs no second look"
            );
        }

        #[tokio::test]
        async fn without_a_picture_model_a_parcel_is_announced_unconfirmed() {
            let mut stage = Stage::new(None);
            assert!(stage.see(vec![left(ParcelSource::Detector, 3, 0.2)]).await);
            let events = stage.events().await;
            assert_eq!(events[0].1["confirmed"], false);
            assert_eq!(events[0].1["judge_reason"], "no picture model");
        }

        #[tokio::test]
        async fn only_an_announced_parcel_is_reported_taken() {
            let judge = Arc::new(FixedParcelJudge::new(ParcelVerdict::Parcel(
                "a sack".into(),
            )));
            let mut stage = Stage::new(Some(judge));
            stage.see(vec![left(ParcelSource::Scene, 1, 0.5)]).await;
            assert!(
                !stage
                    .see(vec![Sighting::Removed {
                        source: ParcelSource::Detector,
                        id: 1
                    }])
                    .await
            );
            assert!(
                stage
                    .see(vec![Sighting::Removed {
                        source: ParcelSource::Scene,
                        id: 1
                    }])
                    .await
            );
            let kinds: Vec<String> = stage.events().await.into_iter().map(|(k, _)| k).collect();
            assert_eq!(kinds, vec!["package", "package_removed"]);
        }
    }
}
