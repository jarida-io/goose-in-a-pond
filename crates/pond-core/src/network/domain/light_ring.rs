//! What the pond's light ring shows (`docs/architecture/pond-light-ring.md`).

use std::fmt;

/// One state at a time; the adapter decides how each one looks.
#[derive(Clone, PartialEq, Eq)]
pub enum RingState {
    Off,
    /// A phone can find the pond over Bluetooth to set it up or give it a network.
    WaitingForSetup,
    /// A pairing code that is also being read aloud.
    PairingCode {
        digits: String,
    },
    JoiningWifi,
    /// Setup or a Wi-Fi join has just finished.
    Ready,
    Resetting,
}

impl RingState {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::WaitingForSetup => "waiting_for_setup",
            Self::PairingCode { .. } => "pairing_code",
            Self::JoiningWifi => "joining_wifi",
            Self::Ready => "ready",
            Self::Resetting => "resetting",
        }
    }
}

/// Never prints the digits, so a log line cannot leak a live pairing code.
impl fmt::Debug for RingState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_the_digits() {
        let state = RingState::PairingCode {
            digits: "482913".into(),
        };
        assert_eq!(format!("{state:?}"), "pairing_code");
    }
}
