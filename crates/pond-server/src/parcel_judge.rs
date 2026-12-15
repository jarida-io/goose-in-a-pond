//! The pond's own picture model as the vision pipeline's [`ParcelJudge`].

use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;

use pond_core::models::domain::message::ImageAttachment;
use pond_core::user_data::domain::vision::{FractionBox, ParcelVerdict};
use pond_core::user_data::ports::vision::ParcelJudge;
use pond_core::user_data::services::parcel_judgement::{
    judgement_prompt, read_verdict, PARCEL_SYSTEM,
};

use crate::engine_runner::{EngineModel, ModelStop};

/// Asks the chat model, on the inference bus's Task lane, whether a candidate is a parcel. A
/// person's turn takes the model first, and the candidate is then announced unconfirmed.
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
        let verdict = match self
            .model
            .complete_seeing(PARCEL_SYSTEM, judgement_prompt(region), picture)
            .await
        {
            Ok(reply) => read_verdict(&reply),
            Err(ModelStop::Cut) => {
                ParcelVerdict::Unchecked("a person's turn took the model".to_string())
            }
            Err(ModelStop::Failed(why)) => ParcelVerdict::Unchecked(why),
        };
        tracing::info!(target: "giap::trace", kind = "parcel_judged", verdict = ?verdict, "the picture model looked at a parcel candidate");
        verdict
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Reads pictures or not, answers one reply, and keeps what it was asked.
    struct Seeing {
        reads: bool,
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
            self.reply.clone()
        }
        async fn reads_pictures(&self) -> bool {
            self.reads
        }
    }

    fn judge(reads: bool, reply: Result<String, ModelStop>) -> (ModelParcelJudge, Arc<Seeing>) {
        let model = Arc::new(Seeing {
            reads,
            reply,
            asked: Mutex::new(Vec::new()),
        });
        (ModelParcelJudge::new(model.clone()), model)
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
