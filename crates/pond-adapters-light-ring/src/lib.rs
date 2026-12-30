//! The pond's light ring (`docs/architecture/pond-light-ring.md`). Drawing runs on its own
//! thread and sleeps whenever the ring is still, so it never competes with a turn.

pub mod config;
pub mod render;
pub mod runner;
pub mod strip;
pub mod wire;

pub use config::{RingConfig, RingKind};
pub use runner::open;
