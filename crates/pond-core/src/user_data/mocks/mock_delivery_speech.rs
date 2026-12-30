//! A [`SpeechTranscriber`] that writes down one fixed line, and a [`DeliverySpeechJudge`] that
//! answers one fixed verdict; both count how often they were asked.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use anyhow::Result;
use async_trait::async_trait;

use crate::user_data::domain::vision::DeliveryVerdict;
use crate::user_data::ports::vision::{DeliverySpeechJudge, SpeechTranscriber};

pub struct FixedTranscriber {
    line: String,
    heard: AtomicUsize,
    prompt: Mutex<Option<String>>,
}

impl FixedTranscriber {
    pub fn new(line: &str) -> Self {
        Self {
            line: line.to_string(),
            heard: AtomicUsize::new(0),
            prompt: Mutex::new(None),
        }
    }

    /// The prompt it was last given.
    pub fn prompt(&self) -> Option<String> {
        self.prompt
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// How many segments it was given.
    pub fn heard(&self) -> usize {
        self.heard.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl SpeechTranscriber for FixedTranscriber {
    async fn transcribe(&self, _samples: &[f32], prompt: &str) -> Result<String> {
        self.heard.fetch_add(1, Ordering::SeqCst);
        *self.prompt.lock().unwrap_or_else(|e| e.into_inner()) = Some(prompt.to_string());
        Ok(self.line.clone())
    }
}

pub struct FixedDeliveryJudge {
    verdict: DeliveryVerdict,
    asked: AtomicUsize,
}

impl FixedDeliveryJudge {
    pub fn new(verdict: DeliveryVerdict) -> Self {
        Self {
            verdict,
            asked: AtomicUsize::new(0),
        }
    }

    /// How many transcripts it was asked about.
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl DeliverySpeechJudge for FixedDeliveryJudge {
    async fn judge(&self, _transcript: &str) -> DeliveryVerdict {
        self.asked.fetch_add(1, Ordering::SeqCst);
        self.verdict.clone()
    }
}
