//! Recording [`LightRing`] standing in for the LEDs.

use std::sync::Mutex;

use crate::network::domain::light_ring::RingState;
use crate::network::ports::light_ring::LightRing;

#[derive(Default)]
pub struct MockLightRing {
    shown: Mutex<Vec<RingState>>,
}

impl MockLightRing {
    pub fn new() -> Self {
        Self::default()
    }

    /// Every state the ring was asked to show, in order.
    pub fn shown(&self) -> Vec<RingState> {
        self.shown.lock().unwrap().clone()
    }
}

impl LightRing for MockLightRing {
    fn show(&self, state: RingState) {
        self.shown.lock().unwrap().push(state);
    }
}
