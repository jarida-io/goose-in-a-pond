//! Whether a door may be unlocked now, decided in code rather than trusted to a prompt.
//!
//! A model that reads an email, a web page or a tool result can be talked into asking for an
//! unlock in the same turn it read it. So an unlock asked for in a conversation is held until the
//! person speaks again: the first request in a turn only records a hold, and the unlock goes
//! through on a call from a *later* turn of the same session, within [`UNLOCK_HOLD`]. Whether that
//! later message said yes is the model's reading, but a person must have spoken after being
//! asked, which nothing a model reads can fake. A call with no live turn behind it (a schedule,
//! or the direct tool dispatch that any paired client and any MCP App iframe can reach) never
//! unlocks: no screen unlocks a door today, and one that does needs its own confirmed path.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a held unlock waits for the person's answer.
pub const UNLOCK_HOLD: Duration = Duration::from_secs(120);

/// Who is asking for an unlock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnlockCaller {
    /// A conversation: its session, and which of its turns is asking.
    Turn { session: String, turn: u64 },
    /// A schedule, a direct dispatch, or a call no live turn accounts for.
    Unattended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockDecision {
    /// Unlock it.
    Go,
    /// Held: ask the person, and unlock on their next message.
    AskFirst,
    /// Already held in this turn: the answer has to come in a new message.
    WaitForAnswer,
    /// Never from here.
    Refused,
}

/// Held unlock requests, by session and door.
#[derive(Debug, Default)]
pub struct UnlockHolds {
    held: Mutex<HashMap<(String, String), (u64, Instant)>>,
}

impl UnlockHolds {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `caller` may unlock `device` at `now`, holding the request when it must wait.
    pub fn decide(&self, caller: &UnlockCaller, device: &str, now: Instant) -> UnlockDecision {
        let (session, turn) = match caller {
            UnlockCaller::Unattended => return UnlockDecision::Refused,
            UnlockCaller::Turn { session, turn } => (session, *turn),
        };
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|_, (_, at)| now.duration_since(*at) < UNLOCK_HOLD);
        let key = (session.clone(), device.to_string());
        match held.get(&key) {
            Some(&(asked, _)) if turn > asked => {
                held.remove(&key);
                UnlockDecision::Go
            }
            Some(_) => UnlockDecision::WaitForAnswer,
            None => {
                held.insert(key, (turn, now));
                UnlockDecision::AskFirst
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(session: &str, turn: u64) -> UnlockCaller {
        UnlockCaller::Turn {
            session: session.into(),
            turn,
        }
    }

    #[test]
    fn a_conversation_unlocks_only_after_the_person_speaks_again() {
        let holds = UnlockHolds::new();
        let t0 = Instant::now();
        assert_eq!(
            holds.decide(&turn("s", 7), "front-door", t0),
            UnlockDecision::AskFirst
        );
        assert_eq!(
            holds.decide(&turn("s", 7), "front-door", t0 + Duration::from_secs(1)),
            UnlockDecision::WaitForAnswer,
            "asking twice in one turn is not an answer"
        );
        assert_eq!(
            holds.decide(&turn("s", 8), "front-door", t0 + Duration::from_secs(20)),
            UnlockDecision::Go
        );
        assert_eq!(
            holds.decide(&turn("s", 9), "front-door", t0 + Duration::from_secs(30)),
            UnlockDecision::AskFirst,
            "one go-ahead opens the door once"
        );
    }

    #[test]
    fn an_answer_after_the_hold_has_lapsed_starts_again() {
        let holds = UnlockHolds::new();
        let t0 = Instant::now();
        holds.decide(&turn("s", 1), "front-door", t0);
        assert_eq!(
            holds.decide(&turn("s", 2), "front-door", t0 + UNLOCK_HOLD),
            UnlockDecision::AskFirst
        );
    }

    #[test]
    fn another_session_or_another_door_is_not_the_answer() {
        let holds = UnlockHolds::new();
        let t0 = Instant::now();
        holds.decide(&turn("kitchen-speaker", 1), "front-door", t0);
        assert_eq!(
            holds.decide(&turn("phone-chat", 2), "front-door", t0),
            UnlockDecision::AskFirst
        );
        assert_eq!(
            holds.decide(&turn("kitchen-speaker", 2), "back-door", t0),
            UnlockDecision::AskFirst
        );
    }

    #[test]
    fn nothing_without_a_live_turn_ever_unlocks() {
        let holds = UnlockHolds::new();
        let t0 = Instant::now();
        for _ in 0..3 {
            assert_eq!(
                holds.decide(&UnlockCaller::Unattended, "front-door", t0),
                UnlockDecision::Refused
            );
        }
    }
}
