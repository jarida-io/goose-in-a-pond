//! A [`ParcelJudge`] that answers one fixed verdict and counts the pictures it was shown.

use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;

use crate::user_data::domain::vision::{FractionBox, ParcelVerdict};
use crate::user_data::ports::vision::ParcelJudge;

pub struct FixedParcelJudge {
    verdict: ParcelVerdict,
    looked: AtomicUsize,
}

impl FixedParcelJudge {
    pub fn new(verdict: ParcelVerdict) -> Self {
        Self {
            verdict,
            looked: AtomicUsize::new(0),
        }
    }

    /// How many candidates it was asked about.
    pub fn looked(&self) -> usize {
        self.looked.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ParcelJudge for FixedParcelJudge {
    async fn judge(&self, _jpeg: &[u8], _region: FractionBox) -> ParcelVerdict {
        self.looked.fetch_add(1, Ordering::SeqCst);
        self.verdict.clone()
    }
}
