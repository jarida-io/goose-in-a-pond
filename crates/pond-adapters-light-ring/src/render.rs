//! How each state looks, as a frame of colours for a ring of `leds`, `t` into the state.

use std::f32::consts::TAU;
use std::time::Duration;

use pond_core::network::domain::light_ring::RingState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

pub const BLACK: Rgb = Rgb(0, 0, 0);
pub const PURPLE: Rgb = Rgb(140, 40, 255);
pub const WHITE: Rgb = Rgb(255, 255, 255);
pub const AMBER: Rgb = Rgb(255, 90, 0);

/// A code needs ten distinct dial positions.
pub const MIN_LEDS: usize = 10;

const BREATH: Duration = Duration::from_millis(3000);
const RESET_BREATH: Duration = Duration::from_millis(1000);
const SPIN: Duration = Duration::from_millis(1000);

/// The code as a dial, 0 at LED 0 and clockwise: a lead-in, each digit lit then a gap (so a
/// repeated digit reads twice), a pause, and again.
const LEAD_IN: Duration = Duration::from_millis(1200);
const DIGIT_ON: Duration = Duration::from_millis(1000);
const DIGIT_GAP: Duration = Duration::from_millis(300);
const END_PAUSE: Duration = Duration::from_millis(1500);

/// Whether the frame changes with time; a still state is drawn once and the thread sleeps.
pub fn animates(state: &RingState) -> bool {
    !matches!(state, RingState::Off | RingState::Ready)
}

pub fn frame(state: &RingState, t: Duration, leds: usize) -> Vec<Rgb> {
    match state {
        RingState::Off => vec![BLACK; leds],
        RingState::Ready => vec![PURPLE; leds],
        RingState::WaitingForSetup => vec![scale(PURPLE, breathe(t, BREATH)); leds],
        RingState::Resetting => vec![scale(AMBER, breathe(t, RESET_BREATH)); leds],
        RingState::JoiningWifi => spinner(t, leds),
        RingState::PairingCode { digits } => dial(digits, t, leds),
    }
}

/// The LED digit `d` lights: `d` tenths of the way round, rounded.
pub fn dial_position(d: u32, leds: usize) -> usize {
    (d as usize * leds + 5) / 10 % leds.max(1)
}

pub fn scale(c: Rgb, level: f32) -> Rgb {
    let level = level.clamp(0.0, 1.0);
    let f = |v: u8| (v as f32 * level).round() as u8;
    Rgb(f(c.0), f(c.1), f(c.2))
}

/// From 0.1 up to 1 and back over `period`, so the ring never looks off while it waits.
fn breathe(t: Duration, period: Duration) -> f32 {
    let phase = (t.as_secs_f32() / period.as_secs_f32()) * TAU;
    0.1 + 0.9 * (0.5 - 0.5 * phase.cos())
}

fn spinner(t: Duration, leds: usize) -> Vec<Rgb> {
    let mut out = vec![BLACK; leds];
    if leds == 0 {
        return out;
    }
    let head = ((t.as_secs_f32() / SPIN.as_secs_f32()) * leds as f32) as usize % leds;
    for (i, level) in [1.0, 0.4, 0.15].into_iter().enumerate() {
        out[(head + leds - i) % leds] = scale(PURPLE, level);
    }
    out
}

fn dial(digits: &str, t: Duration, leds: usize) -> Vec<Rgb> {
    let mut out = vec![BLACK; leds];
    if leds == 0 {
        return out;
    }
    let digits: Vec<u32> = digits.chars().filter_map(|c| c.to_digit(10)).collect();
    let step = DIGIT_ON + DIGIT_GAP;
    let cycle = LEAD_IN + step * digits.len() as u32 + END_PAUSE;
    let at = Duration::from_nanos((t.as_nanos() % cycle.as_nanos().max(1)) as u64);

    if at < LEAD_IN {
        return vec![scale(PURPLE, 0.3); leds];
    }
    // The zero mark stays lit through the digits, so the dial has a top.
    out[0] = scale(PURPLE, 0.3);
    let into = at - LEAD_IN;
    let index = (into.as_nanos() / step.as_nanos()) as usize;
    if let Some(&d) = digits.get(index) {
        let within = into - step * index as u32;
        if within < DIGIT_ON {
            out[dial_position(d, leds)] = WHITE;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(frame: &[Rgb]) -> Vec<usize> {
        (0..frame.len()).filter(|&i| frame[i] == WHITE).collect()
    }

    #[test]
    fn every_digit_has_its_own_position_on_common_rings() {
        for leds in [10, 12, 16, 24, 60] {
            let mut seen: Vec<usize> = (0..10).map(|d| dial_position(d, leds)).collect();
            seen.dedup();
            assert_eq!(seen.len(), 10, "{leds} LEDs");
            assert_eq!(dial_position(0, leds), 0);
        }
    }

    #[test]
    fn the_dial_shows_each_digit_in_turn_with_a_gap_between() {
        let at = |ms: u64| {
            lit(&frame(
                &RingState::PairingCode {
                    digits: "330".into(),
                },
                Duration::from_millis(ms),
                12,
            ))
        };
        assert!(at(0).is_empty(), "lead-in");
        assert_eq!(at(1200), vec![dial_position(3, 12)]);
        assert!(at(2300).is_empty(), "the gap between two 3s");
        assert_eq!(at(2500), vec![dial_position(3, 12)]);
        assert_eq!(at(3800), vec![0]);
        let cycle = 1200 + 3 * 1300 + 1500;
        assert_eq!(at(cycle + 1200), vec![dial_position(3, 12)], "it loops");
    }

    #[test]
    fn still_states_do_not_animate() {
        assert!(!animates(&RingState::Off));
        assert!(!animates(&RingState::Ready));
        assert!(animates(&RingState::WaitingForSetup));
        assert_eq!(
            frame(&RingState::Ready, Duration::ZERO, 12),
            vec![PURPLE; 12]
        );
    }

    #[test]
    fn waiting_breathes_purple_and_never_goes_dark() {
        let dim = frame(&RingState::WaitingForSetup, Duration::ZERO, 12)[0];
        let full = frame(&RingState::WaitingForSetup, Duration::from_millis(1500), 12)[0];
        assert!(dim.2 > 0 && dim.2 < full.2);
        assert_eq!(full, PURPLE);
    }

    #[test]
    fn the_spinner_moves() {
        let a = frame(&RingState::JoiningWifi, Duration::ZERO, 12);
        let b = frame(&RingState::JoiningWifi, Duration::from_millis(500), 12);
        assert_eq!(a[0], PURPLE);
        assert_eq!(b[6], PURPLE);
    }
}
