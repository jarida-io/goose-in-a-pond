//! The bytes each kind of ring takes for one frame.

use crate::render::Rgb;

/// SPI clock for APA102: its own clock line, so any rate it accepts works.
pub const APA102_HZ: u32 = 1_000_000;
/// SPI clock for WS2812: 8 SPI bits per LED bit gives a 1.25 µs bit.
pub const WS2812_HZ: u32 = 6_400_000;

/// Start frame, one `[0xE0 | brightness, B, G, R]` per LED, then enough ones to clock the last
/// LED's data through (half a bit per LED).
pub fn apa102(frame: &[Rgb]) -> Vec<u8> {
    let mut out = vec![0u8; 4];
    for c in frame {
        out.extend_from_slice(&[0xE0 | 0x1F, c.2, c.1, c.0]);
    }
    out.extend(std::iter::repeat_n(0xFF, 4 + frame.len() / 16));
    out
}

/// Zeros the latch reads as reset (over 80 µs at [`WS2812_HZ`]).
const WS2812_RESET: usize = 64;

/// GRB, most significant bit first, each LED bit as one SPI byte: 0 is 312 ns high, 1 is 781 ns.
/// Reset both sides, since some controllers leave MOSI high between transfers.
pub fn ws2812(frame: &[Rgb]) -> Vec<u8> {
    let mut out = vec![0u8; WS2812_RESET];
    for c in frame {
        for byte in [c.1, c.0, c.2] {
            for bit in (0..8).rev() {
                out.push(if byte >> bit & 1 == 1 {
                    0b1111_1000
                } else {
                    0b1100_0000
                });
            }
        }
    }
    out.extend(std::iter::repeat_n(0, WS2812_RESET));
    out
}

/// One line per frame for a microcontroller: `#` and six hex digits per LED, `RRGGBB`.
pub fn serial_line(frame: &[Rgb]) -> Vec<u8> {
    let mut out = String::with_capacity(2 + frame.len() * 6);
    out.push('#');
    for c in frame {
        out.push_str(&format!("{:02x}{:02x}{:02x}", c.0, c.1, c.2));
    }
    out.push('\n');
    out.into_bytes()
}

/// The frame a [`serial_line`] carries, or `None` for anything else, which a microcontroller
/// ignores.
pub fn parse_serial_line(line: &str) -> Option<Vec<Rgb>> {
    let hex = line.trim_end().strip_prefix('#')?;
    if hex.len() % 6 != 0 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    (0..hex.len())
        .step_by(6)
        .map(|i| Some(Rgb(byte(i)?, byte(i + 2)?, byte(i + 4)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apa102_frames_each_led_blue_green_red() {
        let bytes = apa102(&[Rgb(1, 2, 3), Rgb(4, 5, 6)]);
        assert_eq!(&bytes[..4], &[0, 0, 0, 0]);
        assert_eq!(&bytes[4..8], &[0xFF, 3, 2, 1]);
        assert_eq!(&bytes[8..12], &[0xFF, 6, 5, 4]);
        assert!(bytes[12..].iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn ws2812_sends_green_first_one_byte_per_bit() {
        let bytes = ws2812(&[Rgb(0, 0x80, 0)]);
        let led = &bytes[64..64 + 24];
        assert_eq!(led[0], 0b1111_1000, "green's top bit is 1");
        assert!(led[1..].iter().all(|&b| b == 0b1100_0000));
        assert_eq!(bytes.len(), 64 + 24 + 64);
    }

    #[test]
    fn the_serial_line_is_hex_rgb() {
        assert_eq!(
            serial_line(&[Rgb(255, 0, 16), Rgb(0, 0, 0)]),
            b"#ff0010000000\n"
        );
    }

    #[test]
    fn a_serial_line_reads_back_as_its_frame() {
        let frame = [Rgb(255, 0, 16), Rgb(140, 40, 255), Rgb(0, 0, 0)];
        let line = String::from_utf8(serial_line(&frame)).unwrap();
        assert_eq!(parse_serial_line(&line), Some(frame.to_vec()));
    }

    #[test]
    fn anything_but_a_whole_frame_is_ignored() {
        for line in ["", "hello", "#ff00", "#ff00zz", "ff0010"] {
            assert_eq!(parse_serial_line(line), None, "{line:?}");
        }
    }
}
