//! Which state the light ring shows, from what setup, pairing and Wi-Fi report
//! (`docs/architecture/pond-light-ring.md`). Only a change reaches the ring.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::Instant;

use crate::network::domain::light_ring::RingState;
use crate::network::ports::light_ring::LightRing;

/// Long enough to type a code read aloud; a phone can ask for another.
pub const CODE_SHOWN_FOR: Duration = Duration::from_secs(120);
/// How long the ring stays solid after setup finishes before it goes dark.
pub const READY_SHOWN_FOR: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Signals {
    /// `None` until the first report, so a pond that starts set up never flashes ready.
    setup_open: Option<bool>,
    joining: bool,
    code: Option<(String, Instant)>,
    ready_until: Option<Instant>,
    resetting: bool,
}

/// Highest first: resetting, a code, a join, ready, waiting for setup, dark.
fn decide(signals: &Signals, now: Instant) -> RingState {
    if signals.resetting {
        return RingState::Resetting;
    }
    if let Some((digits, until)) = &signals.code {
        if now < *until {
            return RingState::PairingCode {
                digits: digits.clone(),
            };
        }
    }
    if signals.joining {
        return RingState::JoiningWifi;
    }
    if signals.ready_until.is_some_and(|until| now < until) {
        return RingState::Ready;
    }
    if signals.setup_open == Some(true) {
        return RingState::WaitingForSetup;
    }
    RingState::Off
}

pub struct LightRingStatus {
    ring: Arc<dyn LightRing>,
    signals: Mutex<Signals>,
    shown: Mutex<Option<RingState>>,
}

impl LightRingStatus {
    pub fn new(ring: Arc<dyn LightRing>) -> Arc<Self> {
        Arc::new(Self {
            ring,
            signals: Mutex::default(),
            shown: Mutex::default(),
        })
    }

    /// Whether a phone can find the pond for setup now. Closing after it was open means setup
    /// finished, which shows ready.
    pub fn setup_open(self: &Arc<Self>, open: bool) {
        let now = Instant::now();
        let was_open = self.update(|s| {
            let was = s.setup_open.replace(open);
            if was == Some(true) && !open {
                s.ready_until = Some(now + READY_SHOWN_FOR);
            }
            was == Some(true)
        });
        if was_open && !open {
            self.refresh_after(READY_SHOWN_FOR);
        }
        self.apply(now);
    }

    /// A join supersedes the code: the phone has paired by then.
    pub fn joining_started(self: &Arc<Self>) {
        self.update(|s| {
            s.joining = true;
            s.code = None;
        });
        self.apply(Instant::now());
    }

    pub fn joining_ended(self: &Arc<Self>, joined: bool) {
        let now = Instant::now();
        self.update(|s| {
            s.joining = false;
            if joined {
                s.ready_until = Some(now + READY_SHOWN_FOR);
            }
        });
        if joined {
            self.refresh_after(READY_SHOWN_FOR);
        }
        self.apply(now);
    }

    pub fn show_code(self: &Arc<Self>, digits: &str) {
        let now = Instant::now();
        self.update(|s| s.code = Some((digits.to_string(), now + CODE_SHOWN_FOR)));
        self.refresh_after(CODE_SHOWN_FOR);
        self.apply(now);
    }

    pub fn resetting(self: &Arc<Self>, resetting: bool) {
        self.update(|s| s.resetting = resetting);
        self.apply(Instant::now());
    }

    /// What the ring shows now, for the status view and tests.
    pub fn current(&self) -> RingState {
        decide(
            &self.signals.lock().unwrap_or_else(|e| e.into_inner()),
            Instant::now(),
        )
    }

    fn update<T>(&self, f: impl FnOnce(&mut Signals) -> T) -> T {
        f(&mut self.signals.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Both locks held together, so two reports racing cannot leave the ring on the older state.
    fn apply(&self, now: Instant) {
        let signals = self.signals.lock().unwrap_or_else(|e| e.into_inner());
        let state = decide(&signals, now);
        let mut shown = self.shown.lock().unwrap_or_else(|e| e.into_inner());
        if shown.as_ref() != Some(&state) {
            *shown = Some(state.clone());
            self.ring.show(state);
        }
    }

    /// Re-decides once a timed state has run out. Outside a runtime the next report does it.
    fn refresh_after(self: &Arc<Self>, after: Duration) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let this = Arc::downgrade(self);
        runtime.spawn(async move {
            tokio::time::sleep(after + Duration::from_millis(10)).await;
            if let Some(this) = this.upgrade() {
                this.apply(Instant::now());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recording(Mutex<Vec<RingState>>);

    impl LightRing for Recording {
        fn show(&self, state: RingState) {
            self.0.lock().unwrap().push(state);
        }
    }

    fn ring() -> (Arc<Recording>, Arc<LightRingStatus>) {
        let ring = Arc::new(Recording::default());
        (ring.clone(), LightRingStatus::new(ring))
    }

    fn code(digits: &str) -> RingState {
        RingState::PairingCode {
            digits: digits.into(),
        }
    }

    #[test]
    fn a_pond_that_starts_set_up_stays_dark() {
        let (ring, status) = ring();
        status.setup_open(false);
        assert_eq!(*ring.0.lock().unwrap(), vec![RingState::Off]);
    }

    #[test]
    fn journey_one_waits_shows_the_code_joins_then_turns_solid() {
        let (ring, status) = ring();
        status.setup_open(true);
        status.show_code("482913");
        status.joining_started();
        status.joining_ended(true);
        status.setup_open(false);
        assert_eq!(
            *ring.0.lock().unwrap(),
            vec![
                RingState::WaitingForSetup,
                code("482913"),
                RingState::JoiningWifi,
                RingState::Ready,
            ]
        );
    }

    #[test]
    fn a_failed_join_goes_back_to_waiting() {
        let (ring, status) = ring();
        status.setup_open(true);
        status.joining_started();
        status.joining_ended(false);
        assert_eq!(status.current(), RingState::WaitingForSetup);
        assert_eq!(ring.0.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_reset_outranks_everything_and_setup_opens_after_it() {
        let (_ring, status) = ring();
        status.setup_open(false);
        status.show_code("111111");
        status.resetting(true);
        assert_eq!(status.current(), RingState::Resetting);
        status.resetting(false);
        status.update(|s| s.code = None);
        status.setup_open(true);
        assert_eq!(status.current(), RingState::WaitingForSetup);
    }

    #[test]
    fn timed_states_run_out() {
        let now = Instant::now();
        let signals = Signals {
            setup_open: Some(true),
            code: Some(("123456".into(), now + Duration::from_secs(1))),
            ready_until: Some(now + Duration::from_secs(2)),
            ..Signals::default()
        };
        assert_eq!(decide(&signals, now), code("123456"));
        assert_eq!(
            decide(&signals, now + Duration::from_secs(1)),
            RingState::Ready
        );
        assert_eq!(
            decide(&signals, now + Duration::from_secs(2)),
            RingState::WaitingForSetup
        );
    }

    #[test]
    fn a_repeated_report_reaches_the_ring_once() {
        let (ring, status) = ring();
        status.setup_open(true);
        status.setup_open(true);
        assert_eq!(ring.0.lock().unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn the_code_goes_dark_on_its_own() {
        let (ring, status) = ring();
        status.setup_open(false);
        status.show_code("482913");
        tokio::time::sleep(CODE_SHOWN_FOR + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(ring.0.lock().unwrap().last(), Some(&RingState::Off));
    }
}
