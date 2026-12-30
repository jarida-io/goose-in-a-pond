//! The pond's own picture model as the vision pipeline's [`ParcelJudge`].

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;

use pond_core::models::domain::message::ImageAttachment;
use pond_core::user_data::domain::vision::{FractionBox, Frame, ParcelVerdict};
use pond_core::user_data::ports::vision::ParcelJudge;
use pond_core::user_data::services::parcel_judgement::{
    judgement_prompt, read_verdict, PARCEL_SYSTEM,
};

use crate::engine_runner::{EngineModel, ModelStop};

/// What the local engine says when the board has too little memory free to load the picture
/// encoder. Free memory on the Orin swings by 200-300 MB as Whisper, Kokoro and the embedder come
/// and go, so a refusal is worth a second try.
const NO_ROOM: &str = "no room for the multimodal encoder";
/// Further tries after a refusal for memory, and the wait before each. Two tries 10 s apart fit
/// inside the pipeline's 30 s wait for a verdict.
const NO_ROOM_RETRIES: usize = 2;
const NO_ROOM_RETRY_AFTER: Duration = Duration::from_secs(10);

/// Asks the chat model, on the inference bus's Task lane, whether a candidate is a parcel. A
/// person's turn takes the model first, and the candidate is then announced unconfirmed. A
/// refusal for memory is tried again [`NO_ROOM_RETRIES`] times.
pub struct ModelParcelJudge {
    model: Arc<dyn EngineModel>,
}

impl ModelParcelJudge {
    pub fn new(model: Arc<dyn EngineModel>) -> Self {
        Self { model }
    }
}

#[async_trait]
impl ParcelJudge for ModelParcelJudge {
    async fn judge(&self, jpeg: &[u8], region: FractionBox) -> ParcelVerdict {
        if !self.model.reads_pictures().await {
            return ParcelVerdict::Unchecked("the chosen model reads no pictures".to_string());
        }
        let picture = ImageAttachment {
            data: base64::engine::general_purpose::STANDARD.encode(jpeg),
            mime_type: "image/jpeg".to_string(),
        };
        let mut tries = 0;
        let verdict = loop {
            match self
                .model
                .complete_seeing(PARCEL_SYSTEM, judgement_prompt(region), picture.clone())
                .await
            {
                Ok(reply) => break read_verdict(&reply),
                Err(ModelStop::Cut) => {
                    break ParcelVerdict::Unchecked("a person's turn took the model".to_string())
                }
                Err(ModelStop::Failed(why)) if why.contains(NO_ROOM) && tries < NO_ROOM_RETRIES => {
                    tries += 1;
                    tracing::info!(target: "giap::trace", kind = "parcel_judge_retry", try_after_s = NO_ROOM_RETRY_AFTER.as_secs(), tries, "no room for the picture encoder; trying again shortly");
                    tokio::time::sleep(NO_ROOM_RETRY_AFTER).await;
                }
                Err(ModelStop::Failed(why)) => break ParcelVerdict::Unchecked(why),
            }
        };
        tracing::info!(target: "giap::trace", kind = "parcel_judged", verdict = ?verdict, "the picture model looked at a parcel candidate");
        verdict
    }
}

/// How often, and for how long, the warm-up waits for a chat model that reads pictures.
const WARM_POLL: Duration = Duration::from_secs(15);
const WARM_GIVE_UP_AFTER: Duration = Duration::from_secs(600);
/// Tries at warming, and the wait between them, when a person's turn takes the model first or
/// there is no room yet. Right after startup the pond's own pre-warmed sessions run as turns, and
/// the first warm-up on the Jetson was cut by one (2026-12-16).
const WARM_TRIES: usize = 5;
const WARM_RETRY_AFTER: Duration = Duration::from_secs(30);

/// Loads the picture encoder soon after startup, while the board still has room for it, by
/// showing the model one small grey picture. Once loaded it stays above its memory floor, so the
/// first parcel of the day is checked instead of being refused for memory, as happened all
/// morning on the Jetson on 2026-12-16 (needs 610 MB, 400-570 free). Waits for a model that
/// reads pictures, and gives up quietly after ten minutes without one.
pub async fn warm_picture_model(model: Arc<dyn EngineModel>) {
    let waited = tokio::time::Instant::now();
    while !model.reads_pictures().await {
        if waited.elapsed() >= WARM_GIVE_UP_AFTER {
            tracing::info!(target: "giap::trace", kind = "picture_model_warmed", outcome = "no_picture_model", "no picture model to warm for parcel checks");
            return;
        }
        tokio::time::sleep(WARM_POLL).await;
    }
    let picture = match grey_picture() {
        Ok(jpeg) => ImageAttachment {
            data: base64::engine::general_purpose::STANDARD.encode(jpeg),
            mime_type: "image/jpeg".to_string(),
        },
        Err(e) => {
            tracing::warn!(error = %format!("{e:#}"), "could not make the warm-up picture");
            return;
        }
    };
    for tries in 1..=WARM_TRIES {
        let outcome = match model
            .complete_seeing(WARM_SYSTEM, "Reply with OK.".to_string(), picture.clone())
            .await
        {
            Ok(_) => "loaded",
            Err(ModelStop::Cut) => "cut",
            Err(ModelStop::Failed(why)) if why.contains(NO_ROOM) => "no_room",
            Err(ModelStop::Failed(_)) => "failed",
        };
        tracing::info!(target: "giap::trace", kind = "picture_model_warmed", outcome, tries, waited_s = waited.elapsed().as_secs(), "warmed the picture encoder for parcel checks");
        if !matches!(outcome, "cut" | "no_room") {
            return;
        }
        if tries < WARM_TRIES {
            tokio::time::sleep(WARM_RETRY_AFTER).await;
        }
    }
}

const WARM_SYSTEM: &str = "You check that pictures can be read. Reply with the single word OK.";

/// A small grey JPEG: enough to make the engine load its picture encoder.
fn grey_picture() -> anyhow::Result<Vec<u8>> {
    const SIDE: u32 = 64;
    pond_adapters_vision::frame_to_jpeg_bytes(&Frame {
        width: SIDE,
        height: SIDE,
        rgb: vec![128; Frame::expected_len(SIDE, SIDE)],
        captured_at: chrono::Utc::now(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Reads pictures or not, answers `first` in turn and then `reply`, and keeps what it was asked.
    struct Seeing {
        reads: bool,
        first: Mutex<Vec<Result<String, ModelStop>>>,
        reply: Result<String, ModelStop>,
        asked: Mutex<Vec<(String, String)>>,
    }

    #[async_trait]
    impl EngineModel for Seeing {
        async fn complete(&self, _system: &str, _user: String) -> Result<String, ModelStop> {
            unreachable!("a parcel is always judged with its picture")
        }
        async fn complete_seeing(
            &self,
            system: &str,
            user: String,
            picture: ImageAttachment,
        ) -> Result<String, ModelStop> {
            assert_eq!(picture.mime_type, "image/jpeg");
            self.asked.lock().unwrap().push((system.to_string(), user));
            let mut first = self.first.lock().unwrap();
            if first.is_empty() {
                self.reply.clone()
            } else {
                first.remove(0)
            }
        }
        async fn reads_pictures(&self) -> bool {
            self.reads
        }
    }

    fn judge(reads: bool, reply: Result<String, ModelStop>) -> (ModelParcelJudge, Arc<Seeing>) {
        judge_after(reads, Vec::new(), reply)
    }

    fn judge_after(
        reads: bool,
        first: Vec<Result<String, ModelStop>>,
        reply: Result<String, ModelStop>,
    ) -> (ModelParcelJudge, Arc<Seeing>) {
        let model = Arc::new(Seeing {
            reads,
            first: Mutex::new(first),
            reply,
            asked: Mutex::new(Vec::new()),
        });
        (ModelParcelJudge::new(model.clone()), model)
    }

    fn no_room() -> Result<String, ModelStop> {
        Err(ModelStop::Failed(format!(
            "Goose provider error: Execution error: {NO_ROOM}: needs about 610 MiB, 486 MiB free"
        )))
    }

    #[tokio::test(start_paused = true)]
    async fn a_refusal_for_memory_is_tried_again_and_the_later_answer_stands() {
        let (j, model) = judge_after(
            true,
            vec![no_room(), no_room()],
            Ok("{\"parcel\": true, \"reason\": \"a box\"}".into()),
        );
        assert_eq!(
            j.judge(b"jpeg", DOOR).await,
            ParcelVerdict::Parcel("a box".into())
        );
        assert_eq!(model.asked.lock().unwrap().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn memory_that_never_frees_leaves_it_unchecked_after_the_retries() {
        let (j, model) = judge(true, no_room());
        assert!(matches!(
            j.judge(b"jpeg", DOOR).await,
            ParcelVerdict::Unchecked(why) if why.contains(NO_ROOM)
        ));
        assert_eq!(model.asked.lock().unwrap().len(), 1 + NO_ROOM_RETRIES);
    }

    #[tokio::test]
    async fn the_warm_up_shows_a_picture_model_one_small_picture() {
        let (_, model) = judge(true, Ok("OK".into()));
        warm_picture_model(model.clone()).await;
        let asked = model.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].0, WARM_SYSTEM);
    }

    #[tokio::test(start_paused = true)]
    async fn a_warm_up_cut_by_a_turn_tries_again_until_it_loads() {
        let (_, model) = judge_after(true, vec![Err(ModelStop::Cut), no_room()], Ok("OK".into()));
        warm_picture_model(model.clone()).await;
        assert_eq!(model.asked.lock().unwrap().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_warm_up_stops_after_its_tries_or_a_failure_it_cannot_wait_out() {
        let (_, cut) = judge(true, Err(ModelStop::Cut));
        warm_picture_model(cut.clone()).await;
        assert_eq!(cut.asked.lock().unwrap().len(), WARM_TRIES);
        let (_, broken) = judge(true, Err(ModelStop::Failed("bad file".into())));
        warm_picture_model(broken.clone()).await;
        assert_eq!(broken.asked.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_warm_up_gives_up_without_a_picture_model() {
        let (_, model) = judge(false, Ok(String::new()));
        warm_picture_model(model.clone()).await;
        assert!(model.asked.lock().unwrap().is_empty());
    }

    const DOOR: FractionBox = FractionBox {
        x: 0.7,
        y: 0.8,
        w: 0.1,
        h: 0.1,
    };

    #[tokio::test]
    async fn the_model_is_asked_with_the_picture_and_where_to_look() {
        let (j, model) = judge(true, Ok("{\"parcel\": true, \"reason\": \"a box\"}".into()));
        assert_eq!(
            j.judge(b"jpeg", DOOR).await,
            ParcelVerdict::Parcel("a box".into())
        );
        let asked = model.asked.lock().unwrap();
        assert_eq!(asked[0].0, PARCEL_SYSTEM);
        assert!(asked[0].1.contains("bottom right"), "{}", asked[0].1);
    }

    #[tokio::test]
    async fn a_model_that_cannot_look_leaves_the_candidate_unchecked() {
        let (j, model) = judge(false, Ok(String::new()));
        assert!(matches!(
            j.judge(b"jpeg", DOOR).await,
            ParcelVerdict::Unchecked(_)
        ));
        assert!(
            model.asked.lock().unwrap().is_empty(),
            "never asked without pictures"
        );
        let (busy, _) = judge(true, Err(ModelStop::Cut));
        assert_eq!(
            busy.judge(b"jpeg", DOOR).await,
            ParcelVerdict::Unchecked("a person's turn took the model".into())
        );
    }
}
