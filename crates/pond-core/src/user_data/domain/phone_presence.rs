//! Knowing a household member is home because their own phone answers the pond over Bluetooth.
//!
//! A member turns it on from their phone. The phone tells the pond its name, and the pond links
//! that phone to the paired Bluetooth device of the same name ([`match_bluetooth_name`]). From
//! then on the pond asks that address for its name every so often: a remote name request, which
//! a phone with Bluetooth on answers when it is in range, and which connects nothing.
//! [`PresenceTracker`] turns the answers into changes: arrived on the first answer after an absence,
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
    /// Not asked yet since the pond started.
    Unknown,
    Home {
        last_answer: DateTime<Utc>,
    },
    Away,
}

/// One linked phone, and what the pond believes about it.
#[derive(Debug)]
struct Tracked {
    profile_id: String,
    bluetooth_address: String,
    belief: Belief,
}

/// Turns each phone's answers into changes of presence.
#[derive(Debug, Default)]
pub struct PresenceTracker {
    phones: HashMap<String, Tracked>,
}

impl PresenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// One probe of `link`'s phone at `now`; `Some` only when something changed. The pond's first
    /// look only learns where the phone is: nobody was seen to come or go.
    pub fn observe(
        &mut self,
        link: &PhoneLink,
        answered: bool,
        now: DateTime<Utc>,
    ) -> Option<PresenceTransition> {
        let phone = self
            .phones
            .entry(link.device_id.clone())
            .or_insert_with(|| Tracked {
                profile_id: link.profile_id.clone(),
                bluetooth_address: link.bluetooth_address.clone(),
                belief: Belief::Unknown,
            });
        let (next, change) = match (phone.belief, answered) {
            (Belief::Home { .. }, true) => (Belief::Home { last_answer: now }, None),
            (Belief::Unknown, true) => (
                Belief::Home { last_answer: now },
                Some(PresenceTransition::Home),
            ),
            (Belief::Away, true) => (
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
        phone.belief = next;
        change
    }

    /// Whether the phone counts as home now, and when it last answered.
    pub fn status(&self, device_id: &str) -> (bool, Option<DateTime<Utc>>) {
        match self.phones.get(device_id).map(|phone| phone.belief) {
            Some(Belief::Home { last_answer }) => (true, Some(last_answer)),
            _ => (false, None),
        }
    }

    /// Forget every phone not linked as it was, whoever unlinked it. Returns `(device, member)` for
    /// each that counted as home, unless another of the member's phones still does.
    pub fn keep_only(&mut self, linked: &[PhoneLink]) -> Vec<(String, String)> {
        let mut dropped = Vec::new();
        self.phones.retain(|device_id, phone| {
            let kept = linked.iter().any(|link| {
                link.device_id == *device_id
                    && link.profile_id == phone.profile_id
                    && link.bluetooth_address == phone.bluetooth_address
            });
            if !kept && matches!(phone.belief, Belief::Home { .. }) {
                dropped.push((device_id.clone(), phone.profile_id.clone()));
            }
            kept
        });
        dropped.retain(|(_, profile_id)| {
            !self.phones.values().any(|phone| {
                phone.profile_id == *profile_id && matches!(phone.belief, Belief::Home { .. })
            })
        });
        dropped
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

    fn phone(device_id: &str, profile_id: &str) -> PhoneLink {
        PhoneLink {
            device_id: device_id.into(),
            profile_id: profile_id.into(),
            bluetooth_address: "70:4E:E0:F4:2E:EC".into(),
            bluetooth_name: "Emmanuel's A57".into(),
            linked_at: at(0),
        }
    }

    #[test]
    fn a_phone_home_when_the_pond_starts_is_not_an_arrival() {
        let mut t = PresenceTracker::new();
        let p = phone("p", "emmanuel");
        assert_eq!(t.observe(&p, true, at(0)), Some(PresenceTransition::Home));
        assert_eq!(t.observe(&p, true, at(1)), None);
        assert_eq!(t.status("p"), (true, Some(at(1))));
    }

    #[test]
    fn a_missed_answer_or_two_is_not_a_departure() {
        let mut t = PresenceTracker::new();
        let p = phone("p", "emmanuel");
        t.observe(&p, true, at(0));
        assert_eq!(t.observe(&p, false, at(3)), None);
        assert_eq!(t.observe(&p, false, at(9)), None);
        assert_eq!(
            t.observe(&p, true, at(10)),
            None,
            "back before the window, so no change"
        );
    }

    #[test]
    fn ten_silent_minutes_is_a_departure_and_the_next_answer_an_arrival() {
        let mut t = PresenceTracker::new();
        let p = phone("p", "emmanuel");
        t.observe(&p, true, at(0));
        assert_eq!(
            t.observe(&p, false, at(10)),
            Some(PresenceTransition::Departed)
        );
        assert_eq!(t.observe(&p, false, at(11)), None);
        assert_eq!(t.status("p"), (false, None));
        assert_eq!(
            t.observe(&p, true, at(30)),
            Some(PresenceTransition::Arrived)
        );
    }

    #[test]
    fn a_phone_away_when_the_pond_starts_arrives_later_and_never_departs() {
        let mut t = PresenceTracker::new();
        let p = phone("p", "emmanuel");
        assert_eq!(t.observe(&p, false, at(0)), None);
        assert_eq!(t.observe(&p, false, at(60)), None);
        assert_eq!(
            t.observe(&p, true, at(61)),
            Some(PresenceTransition::Arrived)
        );
    }

    #[test]
    fn a_phone_unlinked_at_home_leaves_its_member_unknown_once() {
        let mut t = PresenceTracker::new();
        let p = phone("p", "emmanuel");
        t.observe(&p, true, at(0));
        assert_eq!(t.keep_only(std::slice::from_ref(&p)), []);
        assert_eq!(
            t.keep_only(&[]),
            [("p".to_string(), "emmanuel".to_string())]
        );
        assert_eq!(t.keep_only(&[]), []);
        assert_eq!(t.status("p"), (false, None));
    }

    #[test]
    fn a_member_with_another_phone_at_home_stays_home() {
        let mut t = PresenceTracker::new();
        let (one, two) = (phone("one", "emmanuel"), phone("two", "emmanuel"));
        t.observe(&one, true, at(0));
        t.observe(&two, true, at(0));
        assert_eq!(t.keep_only(std::slice::from_ref(&two)), []);
        assert!(t.status("two").0);
    }

    #[test]
    fn a_phone_linked_to_a_new_address_starts_fresh() {
        let mut t = PresenceTracker::new();
        let old = phone("p", "emmanuel");
        t.observe(&old, true, at(0));
        let new = PhoneLink {
            bluetooth_address: "AA:BB:CC:DD:EE:FF".into(),
            ..old
        };
        assert_eq!(t.keep_only(std::slice::from_ref(&new)).len(), 1);
        assert_eq!(t.observe(&new, false, at(1)), None);
        assert_eq!(t.status("p"), (false, None));
    }
}
