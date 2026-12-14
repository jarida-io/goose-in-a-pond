//! Steps a ring through every state, to check the wiring by eye.
//!
//!   cargo run -p pond-adapters-light-ring --example ring_demo -- [apa102|ws2812|serial:/dev/ttyACM0|term] [leds]
//!
//! `term` (the default) draws the ring in the terminal instead of on hardware.

use std::io::{self, Write};
use std::time::Duration;

use pond_adapters_light_ring::render::Rgb;
use pond_adapters_light_ring::runner::ThreadRing;
use pond_adapters_light_ring::strip::Strip;
use pond_adapters_light_ring::{open, RingConfig};
use pond_core::network::domain::light_ring::RingState;
use pond_core::network::ports::light_ring::LightRing;

struct Terminal;

impl Strip for Terminal {
    fn write(&mut self, frame: &[Rgb]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        write!(out, "\r")?;
        for c in frame {
            write!(out, "\x1b[38;2;{};{};{}m●\x1b[0m ", c.0, c.1, c.2)?;
        }
        out.flush()
    }
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let spec = args.first().map(String::as_str).unwrap_or("term");
    let leds = args.get(1).map(String::as_str);
    let ring: Box<dyn LightRing> = if spec == "term" {
        let leds = leds.and_then(|l| l.parse().ok()).unwrap_or(12);
        Box::new(ThreadRing::spawn(Box::new(Terminal), leds, 255)?)
    } else {
        let config = RingConfig::parse(Some(spec), leds, None)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("no ring named"))?;
        Box::new(ArcRing(open(&config)?))
    };
    let steps = [
        (RingState::WaitingForSetup, 6),
        (
            RingState::PairingCode {
                digits: "482913".into(),
            },
            12,
        ),
        (RingState::JoiningWifi, 4),
        (RingState::Ready, 3),
        (RingState::Resetting, 3),
        (RingState::Off, 1),
    ];
    for (state, secs) in steps {
        eprintln!("\n{}", state.name());
        ring.show(state);
        std::thread::sleep(Duration::from_secs(secs));
    }
    drop(ring);
    std::thread::sleep(Duration::from_millis(100));
    println!();
    Ok(())
}

struct ArcRing(std::sync::Arc<dyn LightRing>);

impl LightRing for ArcRing {
    fn show(&self, state: RingState) {
        self.0.show(state)
    }
}
