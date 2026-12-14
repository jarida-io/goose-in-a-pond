use crate::network::domain::light_ring::RingState;

/// The pond's light ring. `show` never blocks: an adapter draws on its own thread.
pub trait LightRing: Send + Sync {
    fn show(&self, state: RingState);
}
