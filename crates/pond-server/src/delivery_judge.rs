//! The pond's own chat model as the doorstep ear's [`DeliverySpeechJudge`].

use std::sync::Arc;

use async_trait::async_trait;

use pond_core::user_data::domain::vision::DeliveryVerdict;
use pond_core::user_data::ports::vision::DeliverySpeechJudge;
use pond_core::user_data::services::delivery_speech::{
    delivery_prompt, read_delivery_verdict, DELIVERY_SYSTEM,
};

use crate::engine_runner::{EngineModel, ModelStop};

/// Asks the chat model, on the inference bus's Task lane, whether delivery words heard at the
/// door were a delivery. A person's turn takes the model first, and the delivery is then
/// announced unconfirmed.
pub struct ModelDeliveryJudge {
    model: Arc<dyn EngineModel>,
}

impl ModelDeliveryJudge {
    pub fn new(model: Arc<dyn EngineModel>) -> Self {
        Self { model }
    }
}

#[async_trait]
impl DeliverySpeechJudge for ModelDeliveryJudge {
    async fn judge(&self, transcript: &str) -> DeliveryVerdict {
        match self
            .model
            .complete(DELIVERY_SYSTEM, delivery_prompt(transcript))
            .await
        {
            Ok(reply) => read_delivery_verdict(&reply),
            Err(ModelStop::Cut) => {
                DeliveryVerdict::Unchecked("a person's turn took the model".to_string())
            }
            Err(ModelStop::Failed(why)) => DeliveryVerdict::Unchecked(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers one reply and keeps what it was asked.
    struct Text {
        reply: Result<String, ModelStop>,
        asked: Mutex<Vec<(String, String)>>,
    }

    #[async_trait]
    impl EngineModel for Text {
        async fn complete(&self, system: &str, user: String) -> Result<String, ModelStop> {
            self.asked.lock().unwrap().push((system.to_string(), user));
            self.reply.clone()
        }
    }

    fn judge(reply: Result<String, ModelStop>) -> (ModelDeliveryJudge, Arc<Text>) {
        let model = Arc::new(Text {
            reply,
            asked: Mutex::new(Vec::new()),
        });
        (ModelDeliveryJudge::new(model.clone()), model)
    }

    #[tokio::test]
    async fn the_model_is_asked_the_fixed_question_with_the_quoted_transcript() {
        let (judge, model) = judge(Ok(
            r#"{"delivery": true, "reason": "courier at the door"}"#.into()
        ));
        assert_eq!(
            judge.judge("parcel for you").await,
            DeliveryVerdict::Delivery("courier at the door".into())
        );
        let asked = model.asked.lock().unwrap();
        assert_eq!(asked[0].0, DELIVERY_SYSTEM);
        assert_eq!(asked[0].1, "Heard at the door: \"parcel for you\"");
    }

    #[tokio::test]
    async fn a_model_that_cannot_answer_leaves_it_unchecked() {
        let (cut, _) = judge(Err(ModelStop::Cut));
        assert!(matches!(
            cut.judge("parcel").await,
            DeliveryVerdict::Unchecked(_)
        ));
        let (failed, _) = judge(Err(ModelStop::Failed("no model".into())));
        assert_eq!(
            failed.judge("parcel").await,
            DeliveryVerdict::Unchecked("no model".into())
        );
    }
}
