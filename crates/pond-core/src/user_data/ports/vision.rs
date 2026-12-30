//! Driven ports consumed by the vision pipeline in `pond-adapters-vision`.

use anyhow::Result;
use async_trait::async_trait;

use crate::user_data::domain::vision::{
    CapturedFrame, DeliveryVerdict, DetectedObject, Detection, FractionBox, Frame, ParcelVerdict,
};

/// A stream of captured camera frames; `Send` only, as one pipeline task owns and polls it.
#[async_trait]
pub trait FrameSource: Send {
    /// The next frame, or `Ok(None)` when the stream has ended.
    async fn next_frame(&mut self) -> Result<Option<CapturedFrame>>;

    /// Release the camera and wait until it is free; a device reopened before this returns can
    /// still be held by the old capture.
    async fn close(&mut self) {}
}

/// Classifies what a frame shows (pet, package, person); implementations run on-device.
#[async_trait]
pub trait VisionClassifier: Send + Sync {
    /// Detections for `frame`, best first; empty means nothing was recognized.
    async fn classify(&self, frame: &Frame) -> Result<Vec<Detection>>;

    /// Whether [`Self::detect`] says where objects are; without it the pipeline cannot follow people.
    fn locates(&self) -> bool {
        false
    }

    /// Every object in `frame` with its box, from a classifier that [`Self::locates`].
    async fn detect(&self, _frame: &Frame) -> Result<Vec<DetectedObject>> {
        Ok(Vec::new())
    }
}

/// Looks once at a parcel candidate before the household is told: the pond's own picture model,
/// asked whether a parcel, box or bag has been left at `region`. Runs on-device; a model that
/// reads no pictures, or is busy with a person's turn, answers [`ParcelVerdict::Unchecked`].
#[async_trait]
pub trait ParcelJudge: Send + Sync {
    async fn judge(&self, jpeg: &[u8], region: FractionBox) -> ParcelVerdict;
}

/// Writes down one stretch of doorstep speech: 16 kHz mono samples in, text out, with `prompt`
/// read as the text before it so the model leans to the words it holds. Runs on-device; it
/// shares the pond's speech model with the room.
#[async_trait]
pub trait SpeechTranscriber: Send + Sync {
    async fn transcribe(&self, samples: &[f32], prompt: &str) -> Result<String>;
}

/// Asks once whether speech heard at the door was a delivery, before the household is told.
/// Runs on-device; a model that cannot answer gives [`DeliveryVerdict::Unchecked`].
#[async_trait]
pub trait DeliverySpeechJudge: Send + Sync {
    async fn judge(&self, transcript: &str) -> DeliveryVerdict;
}
