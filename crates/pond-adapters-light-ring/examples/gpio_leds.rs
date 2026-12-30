//! Shows the ring on two plain LEDs on GPIO pins, to check the real render and runner code by eye
//! without a ring: one LED lights for purple, the other for amber or the code's white.
//!
//!   cargo run -p pond-adapters-light-ring --example gpio_leds -- [waiting|code|joining|ready|resetting|off] [secs]
//!   cargo run -p pond-adapters-light-ring --example gpio_leds -- bridge /path/to/fifo
//!
//! With no state it steps through all of them. `bridge` stands in for a microcontroller: run a pond
//! with `POND_LIGHT_RING=serial:/path/to/fifo POND_LIGHT_RING_BRIGHTNESS=255` and it shows that
//! pond's ring (at the default brightness, purple is too dim to count as lit).
//!
//! `POND_GPIO_CHIP` (default `/dev/gpiochip0`), `POND_GPIO_PURPLE` and `POND_GPIO_AMBER` (line
//! offsets, default 52 and 51: header pins 38 and 40 on a Jetson Orin Nano, which need
//! `scripts/jetson/pond-leds` first) pick the pins.
//!
//! A plain LED is on or off, so a pixel counts as lit at half its colour's full brightness or more:
//! breathing becomes a blink at the same period, and the spinner shows as solid purple.

use pond_adapters_light_ring::render::{scale, Rgb, AMBER, PURPLE, WHITE};

/// Whether the purple LED and the amber LED are lit for `frame`.
fn two_leds(frame: &[Rgb]) -> (bool, bool) {
    let lit = |target| frame.iter().any(|&c| level_of(c, target) >= 0.5);
    (lit(PURPLE), lit(AMBER) || lit(WHITE))
}

/// How bright `c` is as a share of `target`, or 0 when it is another colour.
fn level_of(c: Rgb, target: Rgb) -> f32 {
    let max = |c: Rgb| c.0.max(c.1).max(c.2) as f32;
    if max(c) == 0.0 {
        return 0.0;
    }
    let level = max(c) / max(target);
    let expected = scale(target, level);
    let near = |a: u8, b: u8| a.abs_diff(b) <= 3;
    if near(c.0, expected.0) && near(c.1, expected.1) && near(c.2, expected.2) {
        level
    } else {
        0.0
    }
}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    gpio::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("gpio_leds drives Linux GPIO; use the ring_demo example here");
}

#[cfg(target_os = "linux")]
mod gpio {
    use std::io::{self, BufRead};
    use std::time::Duration;

    use gpiocdev::line::Value;
    use gpiocdev::Request;
    use pond_adapters_light_ring::render::Rgb;
    use pond_adapters_light_ring::runner::ThreadRing;
    use pond_adapters_light_ring::strip::Strip;
    use pond_adapters_light_ring::wire::parse_serial_line;
    use pond_core::network::domain::light_ring::RingState;
    use pond_core::network::ports::light_ring::LightRing;

    struct Leds {
        req: Request,
        purple: u32,
        amber: u32,
        last: Option<(bool, bool)>,
    }

    impl Leds {
        fn open() -> io::Result<Self> {
            let var = |name, default: &str| std::env::var(name).unwrap_or_else(|_| default.into());
            let line = |name, default| {
                var(name, default)
                    .parse()
                    .map_err(|_| io::Error::other(format!("{name} is not a line number")))
            };
            let (purple, amber) = (
                line("POND_GPIO_PURPLE", "52")?,
                line("POND_GPIO_AMBER", "51")?,
            );
            let req = Request::builder()
                .on_chip(var("POND_GPIO_CHIP", "/dev/gpiochip0"))
                .with_consumer("gpio_leds")
                .with_lines(&[purple, amber])
                .as_output(Value::Inactive)
                .request()
                .map_err(io::Error::other)?;
            Ok(Self {
                req,
                purple,
                amber,
                last: None,
            })
        }

        /// Shows `frame` and says whether either LED changed.
        fn show(&mut self, frame: &[Rgb]) -> io::Result<bool> {
            let state = super::two_leds(frame);
            if self.last == Some(state) {
                return Ok(false);
            }
            let v = |on| if on { Value::Active } else { Value::Inactive };
            self.req
                .set_value(self.purple, v(state.0))
                .map_err(io::Error::other)?;
            self.req
                .set_value(self.amber, v(state.1))
                .map_err(io::Error::other)?;
            self.last = Some(state);
            Ok(true)
        }
    }

    impl Strip for Leds {
        fn write(&mut self, frame: &[Rgb]) -> io::Result<()> {
            self.show(frame).map(drop)
        }
    }

    pub fn main() -> io::Result<()> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().map(String::as_str) == Some("bridge") {
            let path = args
                .get(1)
                .ok_or_else(|| io::Error::other("bridge needs a path"))?;
            return bridge(path);
        }
        steps(
            args.first().map(String::as_str),
            args.get(1).and_then(|s| s.parse().ok()),
        )
    }

    /// Shows one state, or every state in turn, for its time or `secs`.
    fn steps(only: Option<&str>, secs: Option<u64>) -> io::Result<()> {
        let all = [
            (
                "waiting",
                RingState::WaitingForSetup,
                9,
                "purple blinks slowly (3 s cycle)",
            ),
            (
                "code",
                RingState::PairingCode {
                    digits: "482913".into(),
                },
                12,
                "amber flashes 6 times, once per digit",
            ),
            (
                "joining",
                RingState::JoiningWifi,
                4,
                "purple solid (the spinner)",
            ),
            ("ready", RingState::Ready, 3, "purple solid"),
            (
                "resetting",
                RingState::Resetting,
                4,
                "amber blinks fast (1 s cycle)",
            ),
            ("off", RingState::Off, 1, "both off"),
        ];
        let names = "waiting, code, joining, ready, resetting or off";
        let chosen: Vec<_> = all
            .into_iter()
            .filter(|s| only.is_none_or(|name| s.0 == name))
            .collect();
        if chosen.is_empty() {
            return Err(io::Error::other(format!("use {names}")));
        }
        let ring = ThreadRing::spawn(Box::new(Leds::open()?), 12, 255)?;
        for (_, state, default_secs, expect) in chosen {
            let secs = secs.unwrap_or(default_secs);
            println!("{:<18} {secs:>2}s  expect: {expect}", state.name());
            ring.show(state);
            std::thread::sleep(Duration::from_secs(secs));
        }
        drop(ring);
        std::thread::sleep(Duration::from_millis(200));
        Ok(())
    }

    /// Reads a pond's `serial_line`s from `path` and shows each frame, reopening it whenever the
    /// pond closes it. Prints each change, so a run can be checked against what was seen.
    fn bridge(path: &str) -> io::Result<()> {
        let mut leds = Leds::open()?;
        loop {
            for line in io::BufReader::new(std::fs::File::open(path)?).lines() {
                let Some(frame) = parse_serial_line(&line?) else {
                    continue;
                };
                if leds.show(&frame)? {
                    let (purple, amber) = leds.last.unwrap_or_default();
                    println!("purple={} amber={}", purple as u8, amber as u8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pond_adapters_light_ring::render::BLACK;

    #[test]
    fn each_colour_lights_its_own_led() {
        assert_eq!(two_leds(&[PURPLE, BLACK]), (true, false));
        assert_eq!(two_leds(&[BLACK, AMBER]), (false, true));
        assert_eq!(two_leds(&[WHITE]), (false, true));
        assert_eq!(two_leds(&[BLACK; 12]), (false, false));
    }

    #[test]
    fn a_colour_counts_as_lit_from_half_its_brightness() {
        assert_eq!(two_leds(&[scale(PURPLE, 0.6)]), (true, false));
        assert_eq!(two_leds(&[scale(PURPLE, 0.3)]), (false, false));
    }

    #[test]
    fn another_colour_lights_neither() {
        assert_eq!(two_leds(&[Rgb(0, 255, 0)]), (false, false));
    }
}
