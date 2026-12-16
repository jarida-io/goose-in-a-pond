//! Replays recorded doorstep clips through the vision pipeline and counts the parcel events it
//! raises, so a change to package detection is judged on footage rather than on hope (#956).
//!
//! ```text
//! cargo run --release -p pond-adapters-vision-onnx --example vision_eval -- \
//!     --manifest clips/doorstep.json --model ~/.local/share/goose-in-a-pond/models/vision/yolox_nano.onnx
//! ```
//!
//! The manifest lists each clip with how many parcels should be announced in it:
//!
//! ```json
//! {"clips": [
//!   {"path": "parcel-left.mp4", "packages": 1, "note": "courier leaves a box"},
//!   {"path": "bag-carried-past.mp4", "packages": 0}
//! ]}
//! ```
//!
//! Paths are relative to the manifest. A clip plays at its own speed, as a camera would, so a
//! "parcel left" clip must run at least 30 s past the moment the parcel is put down: a parcel
//! counts after keeping its place for 20 s. The ONNX Runtime library is found as the Pond finds
//! it (`ORT_DYLIB_PATH`, else the default search path).
//!
//! The clips show a real doorstep: keep them out of the repository.
//!
//! Exits 0 when every clip raised exactly the parcels it should, 1 otherwise.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use pond_adapters_vision::{
    run_vision_pipeline, CaptureConfig, FfmpegFrameSource, LiveCameraRegistry, VisionPipelineConfig,
};
use pond_adapters_vision_onnx::OnnxVisionClassifier;
use pond_core::shared::services::in_process_event_bus::InProcessEventBus;
use pond_core::user_data::domain::settings::Settings;
use pond_core::user_data::mocks::mock_sensor::MockCameraStorage;
use pond_core::user_data::ports::camera_storage::CameraStorage;
use serde::Deserialize;

const CAMERA: &str = "eval";
/// The rate the Pond's own detector looks at, so a replay sees what the camera path would.
const FPS: u32 = 5;

#[derive(Deserialize)]
struct Manifest {
    clips: Vec<Clip>,
}

#[derive(Deserialize)]
struct Clip {
    path: PathBuf,
    /// Parcels that should be announced in this clip.
    packages: usize,
    #[serde(default)]
    note: String,
}

struct Args {
    manifest: PathBuf,
    model: PathBuf,
    confidence: f64,
}

fn args() -> Result<Args> {
    let mut manifest = None;
    let mut model = None;
    let mut confidence = Settings::default().vision_classifier_confidence;
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().with_context(|| format!("{flag} needs a value"));
        match flag.as_str() {
            "--manifest" => manifest = Some(PathBuf::from(value()?)),
            "--model" => model = Some(PathBuf::from(value()?)),
            "--confidence" => confidence = value()?.parse().context("--confidence")?,
            other => bail!("unknown argument {other}"),
        }
    }
    Ok(Args {
        manifest: manifest.context("--manifest is required")?,
        model: model.context("--model is required")?,
        confidence,
    })
}

/// Share of a clip's length a replay must last; a clip that ends sooner was not read.
const MIN_PLAYED: f64 = 0.8;

/// The clip's length, from `ffprobe`.
fn duration_of(clip: &Path) -> Result<Duration> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
        ])
        .arg(clip)
        .output()
        .context("ffprobe could not be run")?;
    if !out.status.success() {
        bail!("ffprobe could not read {}", clip.display());
    }
    let secs: f64 = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .with_context(|| format!("ffprobe gave no duration for {}", clip.display()))?;
    Ok(Duration::from_secs_f64(secs))
}

/// What one clip raised: parcel events, removals, and everything else.
#[derive(Debug, Default)]
struct Counted {
    packages: usize,
    removed: usize,
    other: usize,
}

async fn replay(
    clip: &Path,
    classifier: Arc<OnnxVisionClassifier>,
    settings: &Settings,
) -> Result<Counted> {
    let mut source = FfmpegFrameSource::spawn(&CaptureConfig {
        input: clip.to_string_lossy().into_owned(),
        fps: FPS,
        ..CaptureConfig::default()
    })
    .with_context(|| format!("could not open {}", clip.display()))?;
    let storage = Arc::new(MockCameraStorage::new());
    let registry = LiveCameraRegistry::new();
    registry.sync_settings(settings);
    let length = duration_of(clip)?;
    let started = Instant::now();
    // The capture reports a clip's end as its stream ending; the time it played says whether
    // that was the end of the footage or a failure to read it.
    let ended = run_vision_pipeline(
        &mut source,
        Some(classifier),
        None,
        storage.clone(),
        Arc::new(InProcessEventBus::new()),
        &registry,
        VisionPipelineConfig {
            camera_id: CAMERA.to_string(),
            ..VisionPipelineConfig::default()
        },
    )
    .await;
    let played = started.elapsed();
    if played.as_secs_f64() < length.as_secs_f64() * MIN_PLAYED {
        bail!(
            "{} stopped after {:.1}s of {:.1}s: {}",
            clip.display(),
            played.as_secs_f64(),
            length.as_secs_f64(),
            ended
                .err()
                .map_or("no reason given".to_string(), |e| e.to_string())
        );
    }
    let mut counted = Counted::default();
    for event in storage.list_events(CAMERA, 10_000).await? {
        match event.event_type.as_str() {
            "package" => counted.packages += 1,
            "package_removed" => counted.removed += 1,
            _ => counted.other += 1,
        }
    }
    Ok(counted)
}

#[tokio::main]
async fn main() -> Result<ExitCode> {
    let args = args()?;
    let manifest: Manifest = serde_json::from_str(
        &std::fs::read_to_string(&args.manifest)
            .with_context(|| format!("could not read {}", args.manifest.display()))?,
    )
    .context("the manifest is not {\"clips\": [{\"path\", \"packages\"}]}")?;
    let base = args.manifest.parent().unwrap_or(Path::new("."));
    let classifier = Arc::new(OnnxVisionClassifier::new(&args.model)?);
    let settings = Settings {
        vision_classifier_confidence: args.confidence,
        ..Settings::default()
    };

    let (mut right, mut missed, mut false_alarms) = (0usize, 0usize, 0usize);
    println!(
        "{:<40} {:>8} {:>8} {:>8} {:>6}  note",
        "clip", "expected", "packages", "removed", "other"
    );
    for clip in &manifest.clips {
        let path = base.join(&clip.path);
        let counted = replay(&path, classifier.clone(), &settings).await?;
        let ok = counted.packages == clip.packages;
        right += usize::from(ok);
        missed += clip.packages.saturating_sub(counted.packages);
        false_alarms += counted.packages.saturating_sub(clip.packages);
        println!(
            "{:<40} {:>8} {:>8} {:>8} {:>6}  {}{}",
            clip.path.display(),
            clip.packages,
            counted.packages,
            counted.removed,
            counted.other,
            if ok { "" } else { "MISMATCH " },
            clip.note,
        );
    }
    let expected: usize = manifest.clips.iter().map(|c| c.packages).sum();
    println!(
        "\n{right}/{} clips right; parcels expected {expected}, missed {missed}, false alarms {false_alarms}",
        manifest.clips.len()
    );
    Ok(if right == manifest.clips.len() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
