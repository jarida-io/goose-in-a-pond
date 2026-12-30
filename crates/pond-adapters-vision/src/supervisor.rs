//! Keeps a capture pipeline per camera matched to the stored settings: starts it, restarts it
//! when a capture setting changes or the stream dies, and stops it when vision or camera consent
//! is off. The main camera (`vision_camera_url`, else one discovered) owns the vision status;
//! each of `vision_extra_cameras` runs beside it and stops when it leaves the list.

use std::collections::HashMap;

use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use pond_core::shared::ports::event_bus::EventBus;
use pond_core::user_data::domain::settings::Settings;
use pond_core::user_data::domain::vision as policy;
use pond_core::user_data::ports::camera_storage::CameraStorage;
use pond_core::user_data::ports::profile::ProfileRepository;
use pond_core::user_data::ports::settings::SettingsRepository;
use pond_core::user_data::ports::vision::{ParcelJudge, VisionClassifier};
use pond_core::user_data::services::face_recognition_slot::FaceRecognitionSlot;
use tokio::sync::watch;

use crate::annotate::KnownPerson;
use crate::capture::{OpenFuture, OpenedSource};
use crate::ffmpeg_source::CaptureConfig;
use crate::live_feed::{LiveCameraRegistry, SourceKind, VisionState};
use crate::motion::MotionConfig;
use crate::pipeline::{run_vision_pipeline, VisionPipelineConfig};
use crate::snapshot::SnapshotConfig;

/// How often settings are re-read; also the longest a revoked consent keeps a camera open.
pub const SETTINGS_POLL_INTERVAL: Duration = Duration::from_secs(2);
pub const RECONNECT_BACKOFF_MIN: Duration = Duration::from_secs(2);
pub const RECONNECT_BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Opens a frame source for a capture config; injected so tests need no ffmpeg or camera.
pub type SourceOpener = Arc<dyn Fn(CaptureConfig) -> OpenFuture + Send + Sync>;
/// Finds a local camera when none is configured.
pub type CameraDiscovery = Arc<dyn Fn() -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub struct SupervisorTiming {
    pub poll: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
}

impl Default for SupervisorTiming {
    fn default() -> Self {
        Self {
            poll: SETTINGS_POLL_INTERVAL,
            backoff_min: RECONNECT_BACKOFF_MIN,
            backoff_max: RECONNECT_BACKOFF_MAX,
        }
    }
}

/// What a running pipeline was started with; a difference in any field means a restart.
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureSpec {
    pub source: String,
    pub source_kind: SourceKind,
    pub camera_id: String,
    pub fps: u32,
    pub motion_threshold: f64,
}

impl CaptureSpec {
    fn capture_config(&self) -> CaptureConfig {
        CaptureConfig {
            input: self.source.clone(),
            fps: self.fps,
            ..Default::default()
        }
    }

    fn pipeline_config(
        &self,
        snapshots: Option<SnapshotConfig>,
        parcel_judge: Option<Arc<dyn ParcelJudge>>,
    ) -> VisionPipelineConfig {
        VisionPipelineConfig {
            camera_id: self.camera_id.clone(),
            motion: MotionConfig {
                changed_fraction: self.motion_threshold,
                min_reference_age: crate::motion::min_reference_age(self.fps),
                ..Default::default()
            },
            min_event_interval: None,
            snapshots,
            parcel_judge,
        }
    }
}

/// What the settings ask the supervisor to do right now.
#[derive(Debug, Clone, PartialEq)]
pub enum DesiredCapture {
    ConsentOff,
    VisionOff,
    NoCamera,
    Capture(CaptureSpec),
}

impl DesiredCapture {
    fn idle_state(&self) -> Option<VisionState> {
        match self {
            DesiredCapture::ConsentOff => Some(VisionState::ConsentOff),
            DesiredCapture::VisionOff => Some(VisionState::Off),
            DesiredCapture::NoCamera => Some(VisionState::NoCamera),
            DesiredCapture::Capture(_) => None,
        }
    }
}

/// Consent first: with cameras off nothing is opened, not even for discovery.
pub fn desired_capture(
    settings: &Settings,
    discover: impl FnOnce() -> Option<String>,
) -> DesiredCapture {
    if !settings.cameras_enabled {
        return DesiredCapture::ConsentOff;
    }
    if !settings.vision_enabled {
        return DesiredCapture::VisionOff;
    }
    let configured = settings.vision_camera_url.trim();
    let (source, source_kind) = if !configured.is_empty() {
        (configured.to_string(), SourceKind::Configured)
    } else if let Some(found) = discover() {
        (found, SourceKind::Discovered)
    } else {
        return DesiredCapture::NoCamera;
    };
    DesiredCapture::Capture(CaptureSpec {
        source,
        source_kind,
        camera_id: policy::camera_id(settings),
        fps: policy::clamp_fps(settings.vision_fps),
        motion_threshold: policy::clamp_motion_threshold(settings.vision_motion_threshold),
    })
}

/// Which camera a supervisor loop keeps running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CameraSlot {
    /// `vision_camera_url`, else a discovered camera; it alone reports the vision status.
    Main,
    /// One of `vision_extra_cameras`, by its id.
    Extra(String),
}

/// What the settings ask of extra camera `id`: [`DesiredCapture::NoCamera`] once it has left the
/// list. Consent and the vision switch govern it as they do the main camera; it shares the main
/// camera's frame rate and motion sensitivity.
pub(crate) fn desired_extra_capture(settings: &Settings, id: &str) -> DesiredCapture {
    if !settings.cameras_enabled {
        return DesiredCapture::ConsentOff;
    }
    if !settings.vision_enabled {
        return DesiredCapture::VisionOff;
    }
    let extras = policy::normalize_extra_cameras(
        &settings.vision_extra_cameras,
        &policy::camera_id(settings),
    );
    let Some(camera) = extras.into_iter().find(|c| c.id == id) else {
        return DesiredCapture::NoCamera;
    };
    DesiredCapture::Capture(CaptureSpec {
        source: camera.url,
        source_kind: SourceKind::Configured,
        camera_id: camera.id,
        fps: policy::clamp_fps(settings.vision_fps),
        motion_threshold: policy::clamp_motion_threshold(settings.vision_motion_threshold),
    })
}

/// Why a running pipeline must stop or restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureChange {
    ConsentRevoked,
    VisionDisabled,
    CameraGone,
    SourceChanged,
    CameraIdChanged,
    FpsChanged,
    MotionThresholdChanged,
}

impl CaptureChange {
    /// A restart keeps capturing with the new values; otherwise capture stops.
    pub fn restarts(&self) -> bool {
        !matches!(
            self,
            CaptureChange::ConsentRevoked
                | CaptureChange::VisionDisabled
                | CaptureChange::CameraGone
        )
    }

    /// The old camera's frames would be stale or no longer allowed.
    fn clears_feed(&self) -> bool {
        !matches!(
            self,
            CaptureChange::SourceChanged
                | CaptureChange::FpsChanged
                | CaptureChange::MotionThresholdChanged
        )
    }

    pub fn reason(&self) -> &'static str {
        match self {
            CaptureChange::ConsentRevoked => "camera consent turned off",
            CaptureChange::VisionDisabled => "vision turned off",
            CaptureChange::CameraGone => "no camera configured or discovered",
            CaptureChange::SourceChanged => "camera address changed",
            CaptureChange::CameraIdChanged => "camera name changed",
            CaptureChange::FpsChanged => "frame rate changed",
            CaptureChange::MotionThresholdChanged => "motion sensitivity changed",
        }
    }
}

/// `None` leaves the running pipeline alone.
pub fn capture_change(running: &CaptureSpec, desired: &DesiredCapture) -> Option<CaptureChange> {
    let next = match desired {
        DesiredCapture::ConsentOff => return Some(CaptureChange::ConsentRevoked),
        DesiredCapture::VisionOff => return Some(CaptureChange::VisionDisabled),
        DesiredCapture::NoCamera => return Some(CaptureChange::CameraGone),
        DesiredCapture::Capture(next) => next,
    };
    if next.source != running.source {
        Some(CaptureChange::SourceChanged)
    } else if next.camera_id != running.camera_id {
        Some(CaptureChange::CameraIdChanged)
    } else if next.fps != running.fps {
        Some(CaptureChange::FpsChanged)
    } else if next.motion_threshold != running.motion_threshold {
        Some(CaptureChange::MotionThresholdChanged)
    } else {
        None
    }
}

/// `rtsp://user:pass@host/x` becomes `rtsp://***@host/x`; anything without credentials is kept.
pub fn redact_source(source: &str) -> String {
    let Some((scheme, rest)) = source.split_once("://") else {
        return source.to_string();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    match authority.rfind('@') {
        Some(at) => format!("{scheme}://***@{}{tail}", &authority[at + 1..]),
        None => source.to_string(),
    }
}

pub struct VisionSupervisor {
    settings: Arc<dyn SettingsRepository>,
    storage: Arc<dyn CameraStorage>,
    bus: Arc<dyn EventBus>,
    registry: LiveCameraRegistry,
    classifier: Option<Arc<dyn VisionClassifier>>,
    face_recognizer: Option<Arc<FaceRecognitionSlot>>,
    profiles: Option<Arc<dyn ProfileRepository>>,
    snapshots: Option<SnapshotConfig>,
    parcel_judge: Option<Arc<dyn ParcelJudge>>,
    open_source: SourceOpener,
    discover: CameraDiscovery,
    timing: SupervisorTiming,
}

enum RunOutcome {
    Ended(anyhow::Result<()>),
    Changed(CaptureChange),
}

impl VisionSupervisor {
    /// The cheapest capture path the camera and host allow, V4L2 discovery and the default timing.
    pub fn new(
        settings: Arc<dyn SettingsRepository>,
        storage: Arc<dyn CameraStorage>,
        bus: Arc<dyn EventBus>,
        registry: LiveCameraRegistry,
    ) -> Self {
        Self {
            settings,
            storage,
            bus,
            registry,
            classifier: None,
            face_recognizer: None,
            profiles: None,
            snapshots: None,
            parcel_judge: None,
            open_source: Arc::new(|cfg| Box::pin(crate::capture::open_capture(cfg))),
            discover: Arc::new(|| {
                crate::discovery::default_camera_source().map(|p| p.to_string_lossy().into_owned())
            }),
            timing: SupervisorTiming::default(),
        }
    }

    pub fn with_classifier(mut self, classifier: Option<Arc<dyn VisionClassifier>>) -> Self {
        self.classifier = classifier;
        self
    }

    /// The picture model that looks at each parcel candidate before it is announced.
    pub fn with_parcel_judge(mut self, judge: Arc<dyn ParcelJudge>) -> Self {
        self.parcel_judge = Some(judge);
        self
    }

    /// Match faces in person and motion events with whatever the slot holds at the time, so
    /// recognition whose models finish downloading after startup is picked up without a restart.
    pub fn with_face_recognizer(mut self, face: Option<Arc<FaceRecognitionSlot>>) -> Self {
        self.face_recognizer = face;
        self
    }

    pub fn with_profile_repo(mut self, profiles: Arc<dyn ProfileRepository>) -> Self {
        self.profiles = Some(profiles);
        self
    }

    pub fn with_snapshots(mut self, snapshots: SnapshotConfig) -> Self {
        self.snapshots = Some(snapshots);
        self
    }

    pub fn with_source_opener(mut self, open: SourceOpener) -> Self {
        self.open_source = open;
        self
    }

    pub fn with_discovery(mut self, discover: CameraDiscovery) -> Self {
        self.discover = discover;
        self
    }

    pub fn with_timing(mut self, timing: SupervisorTiming) -> Self {
        self.timing = timing;
        self
    }

    /// Runs for the life of the process: the main camera here, each extra camera in its own task.
    pub async fn run(self) {
        let classifier_available = self.classifier.is_some();
        self.registry
            .update_status(|s| s.classifier_available = classifier_available);
        let me = Arc::new(self);
        tokio::spawn(me.clone().keep_extras_running());
        me.run_slot(CameraSlot::Main).await;
    }

    /// Starts a loop for each extra camera the settings list that has none; a loop ends itself
    /// when its camera leaves the list or vision or consent goes off.
    async fn keep_extras_running(self: Arc<Self>) {
        let mut running: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
        let mut changes = self.registry.settings_changes();
        loop {
            running.retain(|_, task| !task.is_finished());
            if let Ok(settings) = self.settings.get().await {
                if settings.cameras_enabled && settings.vision_enabled {
                    let main = policy::camera_id(&settings);
                    for camera in
                        policy::normalize_extra_cameras(&settings.vision_extra_cameras, &main)
                    {
                        if running.contains_key(&camera.id) {
                            continue;
                        }
                        let me = self.clone();
                        let slot = CameraSlot::Extra(camera.id.clone());
                        running.insert(
                            camera.id,
                            tokio::spawn(async move { me.run_slot(slot).await }),
                        );
                    }
                }
            }
            self.wait_for_settings(&mut changes).await;
        }
    }

    fn desired_for(&self, settings: &Settings, slot: &CameraSlot) -> DesiredCapture {
        match slot {
            CameraSlot::Main => desired_capture(settings, || (self.discover)()),
            CameraSlot::Extra(id) => desired_extra_capture(settings, id),
        }
    }

    /// Keeps one camera's pipeline running; returns only for an extra camera that is no longer
    /// wanted.
    async fn run_slot(&self, slot: CameraSlot) {
        let main = slot == CameraSlot::Main;
        let mut backoff = self.timing.backoff_min;
        // A change can land as a retry wait ends, where nothing watches for it: the next pass
        // settles the capture it stopped.
        let mut open: Option<CaptureSpec> = None;
        let mut changes = self.registry.settings_changes();

        loop {
            let Some(settings) = self.read_settings().await else {
                self.wait_for_settings(&mut changes).await;
                continue;
            };
            let desired = self.desired_for(&settings, &slot);
            if let Some(spec) = open.take() {
                if let Some(change) = capture_change(&spec, &desired) {
                    self.log_change(&spec, change);
                }
            }
            let spec = match desired {
                DesiredCapture::Capture(spec) => spec,
                idle => {
                    if let CameraSlot::Extra(id) = &slot {
                        tracing::info!(camera = %id, "vision supervisor stopped an extra camera");
                        self.registry.clear_camera(id);
                        return;
                    }
                    self.mark_idle(&idle, &settings);
                    backoff = self.timing.backoff_min;
                    self.wait_for_settings(&mut changes).await;
                    continue;
                }
            };

            if main {
                self.mark_starting(&spec);
            }
            let shown = redact_source(&spec.source);
            let opened = tokio::select! {
                opened = (self.open_source)(spec.capture_config()) => opened,
                change = self.watch_for_change(&spec, &slot, &mut changes) => {
                    self.log_change(&spec, change);
                    backoff = self.timing.backoff_min;
                    continue;
                }
            };
            let OpenedSource {
                mut source,
                capture,
            } = match opened {
                Ok(opened) => opened,
                Err(e) => {
                    let error = format!("{e:#}");
                    tracing::warn!(camera = %spec.camera_id, source = %shown, %error, retry_in = ?backoff, "camera unavailable; retrying");
                    if main {
                        self.mark_reconnecting(error);
                    }
                    match self.wait_out(backoff, &spec, &slot, &mut changes).await {
                        Some(change) => self.log_change(&spec, change),
                        None => {
                            backoff = (backoff * 2).min(self.timing.backoff_max);
                            open = Some(spec);
                        }
                    }
                    continue;
                }
            };

            if main {
                self.registry.update_status(|s| s.capture = Some(capture));
            }
            tracing::info!(camera = %spec.camera_id, source = %shown, fps = spec.fps, capture = capture.as_str(), "vision supervisor started the camera pipeline");
            let started = Utc::now();
            let outcome = tokio::select! {
                ended = run_vision_pipeline(
                    source.as_mut(),
                    self.classifier.clone(),
                    self.face_recognizer.clone(),
                    self.storage.clone(),
                    self.bus.clone(),
                    &self.registry,
                    spec.pipeline_config(self.snapshots.clone(), self.parcel_judge.clone()),
                ) => RunOutcome::Ended(ended),
                change = self.watch_for_change(&spec, &slot, &mut changes) => RunOutcome::Changed(change),
            };
            // The next open of the same camera would find it still held.
            source.close().await;
            if main {
                self.registry.update_status(|s| s.capture = None);
            }

            match outcome {
                RunOutcome::Changed(change) => {
                    self.log_change(&spec, change);
                    if main && change.restarts() {
                        self.registry.update_status(|s| s.restarts += 1);
                    }
                    backoff = self.timing.backoff_min;
                }
                RunOutcome::Ended(ended) => {
                    let produced = self
                        .registry
                        .last_frame_at(&spec.camera_id)
                        .is_some_and(|at| at >= started);
                    if produced {
                        backoff = self.timing.backoff_min;
                    }
                    let error = match ended {
                        Ok(()) => "camera stream ended".to_string(),
                        Err(e) => format!("{e:#}"),
                    };
                    tracing::warn!(camera = %spec.camera_id, source = %shown, %error, retry_in = ?backoff, "camera stream stopped; vision supervisor will reconnect");
                    if main {
                        self.mark_reconnecting(error);
                        self.registry.update_status(|s| s.restarts += 1);
                    }
                    match self.wait_out(backoff, &spec, &slot, &mut changes).await {
                        Some(change) => self.log_change(&spec, change),
                        None => {
                            if !produced {
                                backoff = (backoff * 2).min(self.timing.backoff_max);
                            }
                            open = Some(spec);
                        }
                    }
                }
            }
        }
    }

    async fn read_settings(&self) -> Option<Settings> {
        if let Some(ref profiles) = self.profiles {
            if let Ok(list) = profiles.list().await {
                let mut known = Vec::with_capacity(list.len());
                for p in list {
                    // While the face models download the slot is empty, so nobody counts as enrolled.
                    let face = self
                        .face_recognizer
                        .as_ref()
                        .and_then(|slot| slot.current().ok());
                    let enrollments = match face {
                        Some(face) => face
                            .list_embeddings(&p.id)
                            .await
                            .map(|v| v.len())
                            .unwrap_or(0),
                        None => 0,
                    };
                    known.push(KnownPerson {
                        profile_id: p.id,
                        display_name: p.display_name,
                        enrollments,
                    });
                }
                self.registry.set_known_people(known);
            }
        }
        match self.settings.get().await {
            Ok(settings) => {
                self.registry.sync_settings(&settings);
                Some(settings)
            }
            Err(e) => {
                tracing::warn!(error = %e, "vision supervisor could not read settings");
                None
            }
        }
    }

    async fn wait_for_settings(&self, changes: &mut watch::Receiver<u64>) {
        tokio::select! {
            _ = tokio::time::sleep(self.timing.poll) => {}
            _ = changes.changed() => {}
        }
    }

    /// Returns the first settings change that affects `running`; never returns otherwise.
    async fn watch_for_change(
        &self,
        running: &CaptureSpec,
        slot: &CameraSlot,
        changes: &mut watch::Receiver<u64>,
    ) -> CaptureChange {
        loop {
            self.wait_for_settings(changes).await;
            let Some(settings) = self.read_settings().await else {
                continue;
            };
            let desired = self.desired_for(&settings, slot);
            if let Some(change) = capture_change(running, &desired) {
                return change;
            }
        }
    }

    /// Sleeps `backoff`, cut short by a settings change that affects `spec`.
    async fn wait_out(
        &self,
        backoff: Duration,
        spec: &CaptureSpec,
        slot: &CameraSlot,
        changes: &mut watch::Receiver<u64>,
    ) -> Option<CaptureChange> {
        tokio::select! {
            _ = tokio::time::sleep(backoff) => None,
            change = self.watch_for_change(spec, slot, changes) => Some(change),
        }
    }

    fn log_change(&self, spec: &CaptureSpec, change: CaptureChange) {
        if change.clears_feed() {
            self.registry.clear_camera(&spec.camera_id);
        }
        if change.restarts() {
            tracing::info!(camera = %spec.camera_id, reason = change.reason(), "vision supervisor restarting the camera pipeline");
        } else {
            tracing::info!(camera = %spec.camera_id, reason = change.reason(), "vision supervisor stopped the camera pipeline");
        }
    }

    fn mark_idle(&self, desired: &DesiredCapture, settings: &Settings) {
        let Some(state) = desired.idle_state() else {
            return;
        };
        let camera_id = policy::camera_id(settings);
        self.registry.update_status(|s| {
            s.state = state;
            s.camera_id = Some(camera_id);
            s.source = None;
            s.source_kind = None;
            s.fps = None;
            s.capture = None;
            s.last_error = None;
        });
    }

    fn mark_starting(&self, spec: &CaptureSpec) {
        let source = redact_source(&spec.source);
        self.registry.update_status(|s| {
            if s.state != VisionState::Reconnecting {
                s.state = VisionState::Starting;
            }
            s.camera_id = Some(spec.camera_id.clone());
            s.source = Some(source);
            s.source_kind = Some(spec.source_kind);
            s.fps = Some(spec.fps);
            s.capture = None;
        });
    }

    fn mark_reconnecting(&self, error: String) {
        self.registry.update_status(|s| {
            s.state = VisionState::Reconnecting;
            s.capture = None;
            s.last_error = Some(error);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_feed::CapturePath;
    use async_trait::async_trait;
    use pond_core::shared::services::in_process_event_bus::InProcessEventBus;
    use pond_core::user_data::domain::vision::{CapturedFrame, Frame};
    use pond_core::user_data::mocks::mock_sensor::MockCameraStorage;
    use pond_core::user_data::mocks::mock_settings::MockSettingsRepository;
    use pond_core::user_data::ports::vision::FrameSource;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn enabled() -> Settings {
        Settings {
            vision_enabled: true,
            cameras_enabled: true,
            vision_camera_url: "rtsp://cam.local/stream".into(),
            vision_camera_id: "porch".into(),
            vision_fps: 2,
            vision_motion_threshold: 0.05,
            ..Settings::default()
        }
    }

    fn spec_of(settings: &Settings) -> CaptureSpec {
        match desired_capture(settings, || None) {
            DesiredCapture::Capture(spec) => spec,
            other => panic!("expected a capture, got {other:?}"),
        }
    }

    #[test]
    fn consent_off_wins_over_everything_and_never_runs_discovery() {
        let settings = Settings {
            cameras_enabled: false,
            ..enabled()
        };
        let desired = desired_capture(&settings, || panic!("discovery must not run"));
        assert_eq!(desired, DesiredCapture::ConsentOff);

        let settings = Settings {
            vision_enabled: false,
            ..enabled()
        };
        assert_eq!(
            desired_capture(&settings, || None),
            DesiredCapture::VisionOff
        );
    }

    #[test]
    fn a_configured_url_beats_discovery_and_an_empty_one_falls_back_to_it() {
        let configured = spec_of(&enabled());
        assert_eq!(configured.source, "rtsp://cam.local/stream");
        assert_eq!(configured.source_kind, SourceKind::Configured);

        let blank = Settings {
            vision_camera_url: "  ".into(),
            ..enabled()
        };
        assert_eq!(desired_capture(&blank, || None), DesiredCapture::NoCamera);
        match desired_capture(&blank, || Some("/dev/video0".into())) {
            DesiredCapture::Capture(spec) => {
                assert_eq!(spec.source, "/dev/video0");
                assert_eq!(spec.source_kind, SourceKind::Discovered);
            }
            other => panic!("expected the discovered camera, got {other:?}"),
        }
    }

    #[test]
    fn the_spec_carries_clamped_values() {
        let spec = spec_of(&Settings {
            vision_fps: 60,
            vision_motion_threshold: 0.9,
            vision_camera_id: " ".into(),
            ..enabled()
        });
        assert_eq!(spec.fps, 30);
        assert_eq!(spec.motion_threshold, 0.5);
        assert_eq!(spec.camera_id, policy::DEFAULT_CAMERA_ID);
    }

    #[test]
    fn each_capture_setting_change_restarts_and_nothing_else_does() {
        let base = enabled();
        let running = spec_of(&base);

        let unchanged = Settings {
            vision_event_cooldown_secs: 99,
            vision_event_types: vec!["person".into()],
            vision_face_recognition_enabled: false,
            ..base.clone()
        };
        assert_eq!(
            capture_change(&running, &desired_capture(&unchanged, || None)),
            None,
            "bus settings apply live without a restart"
        );

        let cases: [(Settings, CaptureChange); 4] = [
            (
                Settings {
                    vision_camera_url: "rtsp://other/stream".into(),
                    ..base.clone()
                },
                CaptureChange::SourceChanged,
            ),
            (
                Settings {
                    vision_camera_id: "garage".into(),
                    ..base.clone()
                },
                CaptureChange::CameraIdChanged,
            ),
            (
                Settings {
                    vision_fps: 4,
                    ..base.clone()
                },
                CaptureChange::FpsChanged,
            ),
            (
                Settings {
                    vision_motion_threshold: 0.2,
                    ..base.clone()
                },
                CaptureChange::MotionThresholdChanged,
            ),
        ];
        for (settings, want) in cases {
            let got = capture_change(&running, &desired_capture(&settings, || None));
            assert_eq!(got, Some(want));
            assert!(want.restarts(), "{want:?} keeps capturing");
        }

        // A value that clamps to the running one is not a change.
        let clamped_same = Settings {
            vision_fps: 2,
            vision_motion_threshold: 0.05,
            ..base.clone()
        };
        assert_eq!(
            capture_change(&running, &desired_capture(&clamped_same, || None)),
            None
        );
    }

    #[test]
    fn turning_vision_or_consent_off_stops_rather_than_restarts() {
        let running = spec_of(&enabled());
        for (desired, want) in [
            (DesiredCapture::ConsentOff, CaptureChange::ConsentRevoked),
            (DesiredCapture::VisionOff, CaptureChange::VisionDisabled),
            (DesiredCapture::NoCamera, CaptureChange::CameraGone),
        ] {
            let got = capture_change(&running, &desired).expect("must stop");
            assert_eq!(got, want);
            assert!(!got.restarts());
        }
    }

    #[test]
    fn credentials_never_reach_the_status() {
        assert_eq!(
            redact_source("rtsp://admin:hunter2@192.168.1.20:554/live?ch=1"),
            "rtsp://***@192.168.1.20:554/live?ch=1"
        );
        assert_eq!(
            redact_source("http://user@cam.local/mjpeg"),
            "http://***@cam.local/mjpeg"
        );
        assert_eq!(
            redact_source("rtsp://cam.local/a@b"),
            "rtsp://cam.local/a@b",
            "an @ in the path is not a credential"
        );
        assert_eq!(redact_source("/dev/video0"), "/dev/video0");
    }

    /// A source that yields a frame every few milliseconds until dropped.
    struct EndlessSource;

    #[async_trait]
    impl FrameSource for EndlessSource {
        async fn next_frame(&mut self) -> anyhow::Result<Option<CapturedFrame>> {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Ok(Some(CapturedFrame::Raw(Frame {
                width: 8,
                height: 8,
                rgb: vec![10; Frame::expected_len(8, 8)],
                captured_at: Utc::now(),
            })))
        }
    }

    fn open_as(source: impl FrameSource + 'static, capture: CapturePath) -> OpenFuture {
        let source: Box<dyn FrameSource> = Box::new(source);
        Box::pin(async move { Ok(OpenedSource { source, capture }) })
    }

    fn fast() -> SupervisorTiming {
        SupervisorTiming {
            poll: Duration::from_millis(20),
            backoff_min: Duration::from_millis(20),
            backoff_max: Duration::from_millis(40),
        }
    }

    async fn wait_until(what: &str, mut check: impl FnMut() -> bool) {
        for _ in 0..200 {
            if check() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for: {what}");
    }

    fn with_gate(settings: Settings, url: &str) -> Settings {
        Settings {
            vision_extra_cameras: vec![policy::CameraSource {
                id: "gate".into(),
                url: url.into(),
                audio_url: String::new(),
                listen_for_deliveries: false,
            }],
            ..settings
        }
    }

    #[test]
    fn an_extra_camera_obeys_consent_and_goes_when_it_leaves_the_list() {
        match desired_extra_capture(&with_gate(enabled(), "/dev/video2"), "gate") {
            DesiredCapture::Capture(spec) => {
                assert_eq!(spec.camera_id, "gate");
                assert_eq!(spec.source, "/dev/video2");
                assert_eq!(spec.source_kind, SourceKind::Configured);
            }
            other => panic!("expected a capture, got {other:?}"),
        }
        let off = Settings {
            cameras_enabled: false,
            ..with_gate(enabled(), "/dev/video2")
        };
        assert_eq!(
            desired_extra_capture(&off, "gate"),
            DesiredCapture::ConsentOff
        );
        assert_eq!(
            desired_extra_capture(&enabled(), "gate"),
            DesiredCapture::NoCamera
        );
    }

    #[tokio::test]
    async fn extra_cameras_run_beside_the_main_one_and_stop_when_removed() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings
            .update(&with_gate(enabled(), "/dev/video2"))
            .await
            .unwrap();
        let registry = LiveCameraRegistry::new();
        let sources = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = sources.clone();
        let supervisor = VisionSupervisor::new(
            settings.clone(),
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(fast())
        .with_discovery(Arc::new(|| None))
        .with_source_opener(Arc::new(move |cfg| {
            seen.lock().unwrap().push(cfg.input.clone());
            open_as(EndlessSource, CapturePath::Software)
        }));
        let task = tokio::spawn(supervisor.run());

        wait_until("both live", || {
            registry.is_live("porch") && registry.is_live("gate")
        })
        .await;
        assert_eq!(
            registry.status().camera_id.as_deref(),
            Some("porch"),
            "the main camera keeps the status"
        );

        settings.update(&enabled()).await.unwrap();
        wait_until("gate gone", || !registry.is_live("gate")).await;
        assert!(registry.is_live("porch"));
        assert!(sources.lock().unwrap().contains(&"/dev/video2".to_string()));

        // Back on the list, it starts again.
        settings
            .update(&with_gate(enabled(), "/dev/video2"))
            .await
            .unwrap();
        wait_until("gate back", || registry.is_live("gate")).await;
        task.abort();
    }

    #[tokio::test]
    async fn the_supervisor_follows_settings_live() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings.update(&enabled()).await.unwrap();
        let registry = LiveCameraRegistry::new();
        let opened = Arc::new(AtomicUsize::new(0));
        let opens = opened.clone();
        let supervisor = VisionSupervisor::new(
            settings.clone(),
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(fast())
        .with_discovery(Arc::new(|| None))
        .with_source_opener(Arc::new(move |_| {
            opens.fetch_add(1, Ordering::SeqCst);
            open_as(EndlessSource, CapturePath::Hardware)
        }));
        let task = tokio::spawn(supervisor.run());

        wait_until("running", || {
            registry.status().state == VisionState::Running
        })
        .await;
        assert!(registry.is_live("porch"));
        assert_eq!(opened.load(Ordering::SeqCst), 1);
        assert_eq!(registry.status().capture, Some(CapturePath::Hardware));

        // A capture setting change restarts the pipeline with the new value.
        settings
            .update(&Settings {
                vision_fps: 4,
                ..enabled()
            })
            .await
            .unwrap();
        wait_until("restart", || opened.load(Ordering::SeqCst) == 2).await;
        wait_until("running at 4 fps", || {
            let s = registry.status();
            s.state == VisionState::Running && s.fps == Some(4)
        })
        .await;
        assert_eq!(registry.status().restarts, 1);

        // Revoking consent stops capture and drops the cached frame.
        settings
            .update(&Settings {
                cameras_enabled: false,
                vision_fps: 4,
                ..enabled()
            })
            .await
            .unwrap();
        wait_until("consent off", || {
            registry.status().state == VisionState::ConsentOff
        })
        .await;
        assert!(registry.get_latest_frame("porch").is_none());
        assert_eq!(registry.status().capture, None, "nothing is capturing");
        let opens_when_revoked = opened.load(Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            opened.load(Ordering::SeqCst),
            opens_when_revoked,
            "no capture is attempted while consent is off"
        );
        assert!(registry.get_latest_frame("porch").is_none());

        // Vision off reads as off once consent is back.
        settings
            .update(&Settings {
                vision_enabled: false,
                ..enabled()
            })
            .await
            .unwrap();
        wait_until("off", || registry.status().state == VisionState::Off).await;
        task.abort();
    }

    #[tokio::test]
    async fn a_dying_stream_is_reconnected_and_its_error_shown_until_frames_return() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings.update(&enabled()).await.unwrap();
        let registry = LiveCameraRegistry::new();
        let attempts = Arc::new(AtomicUsize::new(0));
        let tries = attempts.clone();
        let supervisor = VisionSupervisor::new(
            settings,
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(fast())
        .with_source_opener(Arc::new(move |_| {
            if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                return Box::pin(async { Err(anyhow::anyhow!("connection refused")) });
            }
            open_as(EndlessSource, CapturePath::Software)
        }));
        let task = tokio::spawn(supervisor.run());

        wait_until("the failure is visible", || {
            registry
                .status()
                .last_error
                .is_some_and(|e| e.contains("connection refused"))
        })
        .await;
        wait_until("recovered", || {
            registry.status().state == VisionState::Running
        })
        .await;
        assert_eq!(registry.status().last_error, None);
        task.abort();
    }

    #[tokio::test]
    async fn a_settings_save_wakes_the_supervisor_before_its_poll() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings.update(&enabled()).await.unwrap();
        let registry = LiveCameraRegistry::new();
        let supervisor = VisionSupervisor::new(
            settings.clone(),
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(SupervisorTiming {
            poll: Duration::from_secs(3600),
            ..fast()
        })
        .with_source_opener(Arc::new(|_| open_as(EndlessSource, CapturePath::Software)));
        let task = tokio::spawn(supervisor.run());
        wait_until("running", || {
            registry.status().state == VisionState::Running
        })
        .await;

        settings
            .update(&Settings {
                vision_enabled: false,
                ..enabled()
            })
            .await
            .unwrap();
        registry.notify_settings_changed();
        wait_until("stopped on notify", || {
            registry.status().state == VisionState::Off
        })
        .await;
        task.abort();
    }

    #[tokio::test]
    async fn a_reconnected_camera_still_stops_as_soon_as_consent_is_withdrawn() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings.update(&enabled()).await.unwrap();
        let registry = LiveCameraRegistry::new();
        let opens = AtomicUsize::new(0);
        let supervisor = VisionSupervisor::new(
            settings.clone(),
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(SupervisorTiming {
            poll: Duration::from_secs(3600),
            ..fast()
        })
        .with_source_opener(Arc::new(move |_| {
            // Reconnecting puts this camera's wait behind the extra cameras' own.
            if opens.fetch_add(1, Ordering::SeqCst) == 0 {
                open_as(OneFrameSource(false), CapturePath::Software)
            } else {
                open_as(EndlessSource, CapturePath::Software)
            }
        }));
        let task = tokio::spawn(supervisor.run());
        wait_until("running again", || {
            let status = registry.status();
            status.restarts == 1 && status.state == VisionState::Running
        })
        .await;

        settings
            .update(&Settings {
                cameras_enabled: false,
                ..enabled()
            })
            .await
            .unwrap();
        registry.notify_settings_changed();
        wait_until("stopped on notify", || {
            registry.status().state == VisionState::ConsentOff
        })
        .await;
        task.abort();
    }

    /// A stream that dies after each frame.
    struct OneFrameSource(bool);

    #[async_trait]
    impl FrameSource for OneFrameSource {
        async fn next_frame(&mut self) -> anyhow::Result<Option<CapturedFrame>> {
            if std::mem::replace(&mut self.0, true) {
                return Ok(None);
            }
            EndlessSource.next_frame().await
        }
    }

    #[tokio::test]
    async fn consent_withdrawn_as_a_retry_wait_ends_still_clears_the_last_picture() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings.update(&enabled()).await.unwrap();
        let registry = LiveCameraRegistry::new();
        let supervisor = VisionSupervisor::new(
            settings.clone(),
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(SupervisorTiming {
            poll: Duration::from_secs(3600),
            ..fast()
        })
        .with_source_opener(Arc::new(|_| {
            open_as(OneFrameSource(false), CapturePath::Software)
        }));
        let task = tokio::spawn(supervisor.run());
        wait_until("a picture", || !registry.active_cameras().is_empty()).await;

        // Not announced, so only the end of a retry wait can notice it.
        settings
            .update(&Settings {
                cameras_enabled: false,
                ..enabled()
            })
            .await
            .unwrap();
        wait_until("consent off", || {
            registry.status().state == VisionState::ConsentOff
        })
        .await;
        assert!(registry.active_cameras().is_empty());
        task.abort();
    }

    /// A camera only one capture can hold, released a moment after its capture is closed.
    struct ExclusiveSource(Arc<AtomicBool>);

    #[async_trait]
    impl FrameSource for ExclusiveSource {
        async fn next_frame(&mut self) -> anyhow::Result<Option<CapturedFrame>> {
            EndlessSource.next_frame().await
        }

        async fn close(&mut self) {
            tokio::time::sleep(Duration::from_millis(50)).await;
            self.0.store(false, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn a_capture_setting_change_waits_for_the_old_capture_to_let_go() {
        let settings = Arc::new(MockSettingsRepository::new());
        settings.update(&enabled()).await.unwrap();
        let registry = LiveCameraRegistry::new();
        let held = Arc::new(AtomicBool::new(false));
        let busy = Arc::new(AtomicUsize::new(0));
        let (camera, refused) = (held.clone(), busy.clone());
        let supervisor = VisionSupervisor::new(
            settings.clone(),
            Arc::new(MockCameraStorage::new()),
            Arc::new(InProcessEventBus::new()),
            registry.clone(),
        )
        .with_timing(fast())
        .with_source_opener(Arc::new(move |_| {
            if camera.swap(true, Ordering::SeqCst) {
                refused.fetch_add(1, Ordering::SeqCst);
                return Box::pin(async { Err(anyhow::anyhow!("device busy")) });
            }
            open_as(ExclusiveSource(camera.clone()), CapturePath::CameraJpeg)
        }));
        let task = tokio::spawn(supervisor.run());
        wait_until("running", || {
            registry.status().state == VisionState::Running
        })
        .await;

        settings
            .update(&Settings {
                vision_fps: 24,
                ..enabled()
            })
            .await
            .unwrap();
        wait_until("running at 24 fps", || {
            let s = registry.status();
            s.state == VisionState::Running && s.fps == Some(24)
        })
        .await;
        let status = registry.status();
        assert_eq!(busy.load(Ordering::SeqCst), 0, "never opened while held");
        assert_eq!(status.restarts, 1, "one deliberate restart, no reconnect");
        assert_eq!(status.last_error, None);
        assert_eq!(status.capture, Some(CapturePath::CameraJpeg));
        task.abort();
    }
}
