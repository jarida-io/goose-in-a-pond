//! The ring's own thread: it draws a still state once and blocks until the next one, and draws
//! an animated state at [`FRAME`] intervals.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pond_core::network::domain::light_ring::RingState;
use pond_core::network::ports::light_ring::LightRing;

use crate::config::{RingConfig, RingKind};
use crate::render::{self, Rgb};
use crate::strip::{Serial, Spi, Strip};
use crate::wire;

/// 25 frames a second: smooth enough for a breath, a few hundred bytes a frame.
pub const FRAME: Duration = Duration::from_millis(40);

/// Opens the configured ring. An error means the device could not be opened or set up.
pub fn open(config: &RingConfig) -> io::Result<Arc<dyn LightRing>> {
    let strip: Box<dyn Strip> = match &config.kind {
        RingKind::Log => return Ok(Arc::new(LogRing)),
        RingKind::Apa102(device) => Box::new(Spi::open(device, wire::APA102_HZ, wire::apa102)?),
        RingKind::Ws2812(device) => Box::new(Spi::open(device, wire::WS2812_HZ, wire::ws2812)?),
        RingKind::Serial(device) => Box::new(Serial::open(device)?),
    };
    Ok(Arc::new(ThreadRing::spawn(
        strip,
        config.leds,
        config.brightness,
    )?))
}

/// Logs each state; the digits never reach the log.
pub struct LogRing;

impl LightRing for LogRing {
    fn show(&self, state: RingState) {
        tracing::info!(
            kind = "light_ring",
            state = state.name(),
            "light ring changed"
        );
    }
}

pub struct ThreadRing {
    tx: Mutex<Sender<RingState>>,
}

impl ThreadRing {
    pub fn spawn(strip: Box<dyn Strip>, leds: usize, brightness: u8) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("light-ring".into())
            .spawn(move || run(rx, strip, leds, brightness))?;
        Ok(Self { tx: Mutex::new(tx) })
    }
}

impl LightRing for ThreadRing {
    fn show(&self, state: RingState) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(state);
    }
}

fn run(rx: Receiver<RingState>, mut strip: Box<dyn Strip>, leds: usize, brightness: u8) {
    let level = brightness as f32 / 255.0;
    let mut state = RingState::Off;
    let mut since = Instant::now();
    let mut failing = false;
    loop {
        let frame: Vec<Rgb> = render::frame(&state, since.elapsed(), leds)
            .into_iter()
            .map(|c| render::scale(c, level))
            .collect();
        match strip.write(&frame) {
            Ok(()) if failing => {
                failing = false;
                tracing::info!(
                    kind = "light_ring_recovered",
                    "the light ring is drawing again"
                );
            }
            Err(error) if !failing => {
                failing = true;
                tracing::warn!(kind = "light_ring_failed", %error, "the light ring could not be drawn");
            }
            _ => {}
        }

        let next = if render::animates(&state) {
            match rx.recv_timeout(FRAME) {
                Ok(next) => Some(next),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(next) => Some(next),
                Err(_) => break,
            }
        };
        if let Some(mut next) = next {
            while let Ok(newer) = rx.try_recv() {
                next = newer;
            }
            tracing::debug!(
                kind = "light_ring",
                state = next.name(),
                "light ring changed"
            );
            state = next;
            since = Instant::now();
        }
    }
    let _ = strip.write(&vec![Rgb::default(); leds]);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Counting(Arc<Mutex<Vec<Vec<Rgb>>>>);

    impl Strip for Counting {
        fn write(&mut self, frame: &[Rgb]) -> io::Result<()> {
            self.0.lock().unwrap().push(frame.to_vec());
            Ok(())
        }
    }

    fn ring() -> (ThreadRing, Arc<Mutex<Vec<Vec<Rgb>>>>) {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let ring = ThreadRing::spawn(Box::new(Counting(frames.clone())), 12, 255).unwrap();
        (ring, frames)
    }

    #[test]
    fn a_still_ring_draws_once_and_sleeps() {
        let (ring, frames) = ring();
        ring.show(RingState::Ready);
        std::thread::sleep(Duration::from_millis(300));
        let drawn = frames.lock().unwrap().len();
        assert_eq!(drawn, 2, "dark at start, then ready once");
        assert_eq!(frames.lock().unwrap()[1], vec![render::PURPLE; 12]);
    }

    #[test]
    fn an_animated_state_draws_until_it_stops() {
        let (ring, frames) = ring();
        ring.show(RingState::WaitingForSetup);
        std::thread::sleep(Duration::from_millis(400));
        ring.show(RingState::Off);
        std::thread::sleep(Duration::from_millis(100));
        let drawn = frames.lock().unwrap().len();
        assert!((5..=14).contains(&drawn), "{drawn} frames in 0.4 s");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            frames.lock().unwrap().len(),
            drawn,
            "nothing drawn while dark"
        );
    }

    #[test]
    fn dropping_the_ring_turns_it_off() {
        let (ring, frames) = ring();
        ring.show(RingState::Ready);
        drop(ring);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            frames.lock().unwrap().last(),
            Some(&vec![Rgb::default(); 12])
        );
    }

    #[test]
    fn brightness_scales_every_frame() {
        let frames = Arc::new(Mutex::new(Vec::new()));
        let ring = ThreadRing::spawn(Box::new(Counting(frames.clone())), 12, 64).unwrap();
        ring.show(RingState::Ready);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(
            frames.lock().unwrap()[1][0],
            render::scale(render::PURPLE, 64.0 / 255.0)
        );
    }
}
