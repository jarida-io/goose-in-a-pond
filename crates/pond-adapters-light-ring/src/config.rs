//! Which ring the pond has, from `POND_LIGHT_RING`, `POND_LIGHT_RING_LEDS` and
//! `POND_LIGHT_RING_BRIGHTNESS`. Unset means no ring.

use std::path::PathBuf;

use crate::render::MIN_LEDS;

pub const RING_ENV: &str = "POND_LIGHT_RING";
pub const LEDS_ENV: &str = "POND_LIGHT_RING_LEDS";
pub const BRIGHTNESS_ENV: &str = "POND_LIGHT_RING_BRIGHTNESS";

const DEFAULT_SPI: &str = "/dev/spidev0.0";
const DEFAULT_LEDS: usize = 12;
/// A quarter: bright enough across a room, and 12 LEDs stay well inside a header pin's current.
const DEFAULT_BRIGHTNESS: u8 = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RingKind {
    Apa102(PathBuf),
    Ws2812(PathBuf),
    /// A microcontroller on a USB serial port, fed [`crate::wire::serial_line`].
    Serial(PathBuf),
    /// No hardware: state changes are logged, never the digits.
    Log,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingConfig {
    pub kind: RingKind,
    pub leds: usize,
    pub brightness: u8,
}

impl RingConfig {
    pub fn from_env() -> Result<Option<Self>, String> {
        let var = |name| std::env::var(name).ok();
        Self::parse(
            var(RING_ENV).as_deref(),
            var(LEDS_ENV).as_deref(),
            var(BRIGHTNESS_ENV).as_deref(),
        )
    }

    /// `apa102[:device]`, `ws2812[:device]` (both default to `/dev/spidev0.0`),
    /// `serial:device`, `log`, or `none`.
    pub fn parse(
        spec: Option<&str>,
        leds: Option<&str>,
        brightness: Option<&str>,
    ) -> Result<Option<Self>, String> {
        let spec = spec.map(str::trim).unwrap_or_default();
        let (name, device) = match spec.split_once(':') {
            Some((name, device)) => (name, Some(PathBuf::from(device))),
            None => (spec, None),
        };
        let spi = || device.clone().unwrap_or_else(|| PathBuf::from(DEFAULT_SPI));
        let kind =
            match name.to_ascii_lowercase().as_str() {
                "" | "none" | "off" => return Ok(None),
                "apa102" | "sk9822" => RingKind::Apa102(spi()),
                "ws2812" | "neopixel" => RingKind::Ws2812(spi()),
                "serial" => RingKind::Serial(device.ok_or_else(|| {
                    format!("{RING_ENV}=serial needs a port: serial:/dev/ttyACM0")
                })?),
                "log" => RingKind::Log,
                other => {
                    return Err(format!(
                        "{RING_ENV}={other} is not a ring: use apa102, ws2812, serial, log or none"
                    ))
                }
            };
        let leds = match leds.map(str::trim) {
            None | Some("") => DEFAULT_LEDS,
            Some(v) => v
                .parse::<usize>()
                .ok()
                .filter(|n| (MIN_LEDS..=255).contains(n))
                .ok_or_else(|| {
                    format!("{LEDS_ENV}={v}: a ring needs {MIN_LEDS} to 255 LEDs to show a code")
                })?,
        };
        let brightness = match brightness.map(str::trim) {
            None | Some("") => DEFAULT_BRIGHTNESS,
            Some(v) => v
                .parse::<u8>()
                .ok()
                .filter(|&b| b > 0)
                .ok_or_else(|| format!("{BRIGHTNESS_ENV}={v}: use 1 to 255"))?,
        };
        Ok(Some(Self {
            kind,
            leds,
            brightness,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(spec: &str) -> RingKind {
        RingConfig::parse(Some(spec), None, None)
            .unwrap()
            .unwrap()
            .kind
    }

    #[test]
    fn unset_means_no_ring() {
        assert_eq!(RingConfig::parse(None, None, None), Ok(None));
        assert_eq!(RingConfig::parse(Some("none"), None, None), Ok(None));
    }

    #[test]
    fn every_kind_parses_and_spi_defaults_its_device() {
        assert_eq!(kind("apa102"), RingKind::Apa102(DEFAULT_SPI.into()));
        assert_eq!(
            kind("ws2812:/dev/spidev1.0"),
            RingKind::Ws2812("/dev/spidev1.0".into())
        );
        assert_eq!(
            kind("serial:/dev/ttyACM0"),
            RingKind::Serial("/dev/ttyACM0".into())
        );
        assert_eq!(kind("log"), RingKind::Log);
    }

    #[test]
    fn mistakes_are_refused_with_the_fix() {
        assert!(RingConfig::parse(Some("serial"), None, None)
            .unwrap_err()
            .contains("ttyACM0"));
        assert!(RingConfig::parse(Some("lights"), None, None).is_err());
        assert!(RingConfig::parse(Some("log"), Some("8"), None)
            .unwrap_err()
            .contains("10 to 255"));
        assert!(RingConfig::parse(Some("log"), None, Some("0")).is_err());
    }

    #[test]
    fn defaults_are_twelve_leds_at_a_quarter() {
        let config = RingConfig::parse(Some("log"), None, None).unwrap().unwrap();
        assert_eq!((config.leds, config.brightness), (12, 64));
    }
}
