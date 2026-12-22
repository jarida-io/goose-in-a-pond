//! Knowing a household member is home because their own phone answers the pond over Bluetooth.
//!
//! A member turns it on from their phone. The phone tells the pond its name, and the pond links
//! that phone to the paired Bluetooth device of the same name ([`match_bluetooth_name`]). From
//! then on the pond asks that address for its name every so often: a remote name request, which
//! a phone with Bluetooth on answers when it is in range, and which connects nothing.
//! [`PresenceTracker`] turns the answers into edges: arrived on the first answer after an absence,
//! departed once the phone has not answered for [`DEPART_AFTER_MINUTES`]. Nothing leaves the pond.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::shared::domain::session_activity::PresenceTransition;

/// How long a linked phone must stay silent before its member counts as gone. A phone in a pocket
/// misses a request now and then, and a household does not want "left" for a walk to the gate.
pub const DEPART_AFTER_MINUTES: i64 = 10;

/// How often the pond asks each linked phone.
pub const PROBE_EVERY_SECS: u64 = 60;

/// One member's phone, linked to the Bluetooth address it answers on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhoneLink {
    /// The paired app's device row: the phone that turned this on, and the only one that may
    /// turn it off.
    pub device_id: String,
    pub profile_id: String,
    pub bluetooth_address: String,
    /// The Bluetooth name it was matched by, for the household to recognise.
    pub bluetooth_name: String,
    pub linked_at: DateTime<Utc>,
}

/// Why a phone could not be linked by its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameMatch {
    /// No paired Bluetooth device has this name: the phone has to be paired with the pond first.
    NotPaired,
    /// More than one does, so the pond cannot tell which is this phone.
    Ambiguous,
}

impl NameMatch {
    /// The refusal code the API answers with.
    pub fn code(self) -> &'static str {
        match self {
            NameMatch::NotPaired => "phone_not_paired",
            NameMatch::Ambiguous => "phone_name_ambiguous",
        }
    }
}

/// The address of the one paired device called `device_name`, compared without case or
/// surrounding space. `paired` is `(address, name)`.
pub fn match_bluetooth_name(
    device_name: &str,
    paired: &[(String, String)],
) -> Result<String, NameMatch> {
    let wanted = device_name.trim().to_lowercase();
    if wanted.is_empty() {
        return Err(NameMatch::NotPaired);
    }
    let mut found = paired
        .iter()
        .filter(|(_, name)| name.trim().to_lowercase() == wanted)
        .map(|(address, _)| address);
    match (found.next(), found.next()) {
        (Some(address), None) => Ok(address.clone()),
        (Some(_), Some(_)) => Err(NameMatch::Ambiguous),
        (None, _) => Err(NameMatch::NotPaired),
    }
}

/// What the pond believes about one phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Belief {
    /// Not asked yet since the pond started: no edge is owed either way.
    Unknown,
    Home {
        last_answer: DateTime<Utc>,
    },
    Away,
}

/// Turns each phone's answers into arrived and departed edges.
#[derive(Debug, Default)]
pub struct PresenceTracker {
    beliefs: HashMap<String, Belief>,
}

impl PresenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// One probe of `device_id`'s phone at `now`. `Some` only on an edge. A phone unanswered on
    /// the pond's first look is taken as away without a departure: nobody was seen to leave.
    pub fn observe(
        &mut self,
        device_id: &str,
        answered: bool,
        now: DateTime<Utc>,
    ) -> Option<PresenceTransition> {
        let belief = self
            .beliefs
            .get(device_id)
            .copied()
            .unwrap_or(Belief::Unknown);
        let (next, edge) = match (belief, answered) {
            (Belief::Home { .. }, true) => (Belief::Home { last_answer: now }, None),
            (_, true) => (
                Belief::Home { last_answer: now },
                Some(PresenceTransition::Arrived),
            ),
            (Belief::Home { last_answer }, false)
                if now - last_answer >= Duration::minutes(DEPART_AFTER_MINUTES) =>
            {
                (Belief::Away, Some(PresenceTransition::Departed))
            }
            (home @ Belief::Home { .. }, false) => (home, None),
            (_, false) => (Belief::Away, None),
        };
        self.beliefs.insert(device_id.to_string(), next);
        edge
    }

    /// Whether the phone counts as home now, and when it last answered.
    pub fn status(&self, device_id: &str) -> (bool, Option<DateTime<Utc>>) {
        match self.beliefs.get(device_id) {
            Some(Belief::Home { last_answer }) => (true, Some(*last_answer)),
            _ => (false, None),
        }
    }

    /// Forget a phone that was unlinked, so linking it again starts fresh.
    pub fn forget(&mut self, device_id: &str) {
        self.beliefs.remove(device_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(minute: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-17T18:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
            + Duration::minutes(minute)
    }

    fn paired() -> Vec<(String, String)> {
        vec![
            ("70:4E:E0:F4:2E:EC".into(), "Emmanuel's A57".into()),
            ("0F:A1:83:99:64:30".into(), "Beat Pro".into()),
        ]
    }

    #[test]
    fn a_phone_is_matched_by_its_name_whatever_the_case() {
        assert_eq!(
            match_bluetooth_name(" emmanuel's a57 ", &paired()),
            Ok("70:4E:E0:F4:2E:EC".to_string())
        );
        assert_eq!(
            match_bluetooth_name("Pixel 8", &paired()),
            Err(NameMatch::NotPaired)
        );
        assert_eq!(
            match_bluetooth_name("", &paired()),
            Err(NameMatch::NotPaired)
        );
    }

    #[test]
    fn two_devices_with_the_phones_name_are_refused_not_guessed() {
        let mut twins = paired();
        twins.push(("AA:BB:CC:DD:EE:FF".into(), "Emmanuel's A57".into()));
        assert_eq!(
            match_bluetooth_name("Emmanuel's A57", &twins),
            Err(NameMatch::Ambiguous)
        );
    }

    #[test]
    fn the_first_answer_is_an_arrival_and_later_answers_are_not() {
        let mut t = PresenceTracker::new();
        assert_eq!(
            t.observe("p", true, at(0)),
            Some(PresenceTransition::Arrived)
        );
        assert_eq!(t.observe("p", true, at(1)), None);
        assert_eq!(t.status("p"), (true, Some(at(1))));
    }

    #[test]
    fn a_missed_answer_or_two_is_not_a_departure() {
        let mut t = PresenceTracker::new();
        t.observe("p", true, at(0));
        assert_eq!(t.observe("p", false, at(3)), None);
        assert_eq!(t.observe("p", false, at(9)), None);
        assert_eq!(
            t.observe("p", true, at(10)),
            None,
            "back before the window, so no edge"
        );
    }

    #[test]
    fn ten_silent_minutes_is_a_departure_and_the_next_answer_an_arrival() {
        let mut t = PresenceTracker::new();
        t.observe("p", true, at(0));
        assert_eq!(
            t.observe("p", false, at(10)),
            Some(PresenceTransition::Departed)
        );
        assert_eq!(t.observe("p", false, at(11)), None);
        assert_eq!(t.status("p"), (false, None));
        assert_eq!(
            t.observe("p", true, at(30)),
            Some(PresenceTransition::Arrived)
        );
    }

    #[test]
    fn a_phone_silent_from_the_start_never_departs() {
        let mut t = PresenceTracker::new();
        assert_eq!(t.observe("p", false, at(0)), None);
        assert_eq!(t.observe("p", false, at(60)), None);
    }

    #[test]
    fn an_unlinked_phone_starts_fresh() {
        let mut t = PresenceTracker::new();
        t.observe("p", true, at(0));
        t.forget("p");
        assert_eq!(t.status("p"), (false, None));
        assert_eq!(
            t.observe("p", true, at(1)),
            Some(PresenceTransition::Arrived)
        );
    }
}
