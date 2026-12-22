//! Linking a paired dashboard to the household member who uses it, approved on that member's phone.
//!
//! The dashboard keeps its client id in the browser's storage, which is per address: a new address,
//! another browser or cleared site data pairs it again as a new device that belongs to nobody, and
//! an unattributed device reads only the conversations bound to nobody. A link request names the
//! member; it takes effect only when that member (or the main member) approves it from a device of
//! their own, so standing at a dashboard is never enough to read someone's conversations.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// How long a link request waits for its answer, as long as a pairing code lives.
pub const LINK_REQUEST_TTL_MINUTES: i64 = 10;

/// A member's other dashboards unseen for this long are retired when a new one is linked to them.
/// Shorter would retire one still in use: the desktop app and a browser are both dashboards.
pub const STALE_DASHBOARD_DAYS: i64 = 7;

/// A request that a paired device become a member's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceLinkRequest {
    pub id: String,
    /// The paired device asking, as `devices.id` names it.
    pub device_id: String,
    /// Its name when it asked, for the member deciding.
    pub device_name: String,
    /// The member it asks to become.
    pub profile_id: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

impl DeviceLinkRequest {
    /// A new request from `device_id` to become `profile_id`'s, open until the TTL passes.
    pub fn new(
        id: String,
        device_id: String,
        device_name: String,
        profile_id: String,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id,
            device_id,
            device_name,
            profile_id,
            created_at: now,
            expires_at: now + Duration::minutes(LINK_REQUEST_TTL_MINUTES),
        }
    }

    /// Whether it can still be answered at `now`.
    pub fn is_open(&self, now: DateTime<Utc>) -> bool {
        now < self.expires_at
    }
}

/// Who may answer a request to become `requested`'s: that member, from a device of their own, or
/// the main member. Nobody answers from an unattributed device, a dashboard included.
pub fn may_answer(requested: &str, caller: Option<&str>, main_member: Option<&str>) -> bool {
    match caller {
        Some(caller) => caller == requested || Some(caller) == main_member,
        None => false,
    }
}

/// A dashboard as retirement reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardRow {
    pub id: String,
    pub profile_id: Option<String>,
    pub last_seen: Option<DateTime<Utc>>,
}

/// The member's other dashboards to retire once `linked` becomes theirs: those unseen for
/// [`STALE_DASHBOARD_DAYS`], or never seen. One seen since stays, and so does anyone else's.
pub fn dashboards_to_retire(
    rows: &[DashboardRow],
    linked: &str,
    member: &str,
    now: DateTime<Utc>,
) -> Vec<String> {
    let cutoff = now - Duration::days(STALE_DASHBOARD_DAYS);
    rows.iter()
        .filter(|row| row.id != linked && row.profile_id.as_deref() == Some(member))
        .filter(|row| row.last_seen.is_none_or(|seen| seen < cutoff))
        .map(|row| row.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn a_request_closes_after_its_ten_minutes() {
        let now = at("2026-12-17T01:00:00Z");
        let request = DeviceLinkRequest::new(
            "r1".into(),
            "pond-desktop-c6fb8577".into(),
            "Pond dashboard".into(),
            "emmanuel".into(),
            now,
        );
        assert!(request.is_open(now + Duration::minutes(9)));
        assert!(!request.is_open(now + Duration::minutes(LINK_REQUEST_TTL_MINUTES)));
    }

    #[test]
    fn only_the_member_or_the_main_member_answers() {
        assert!(may_answer("emmanuel", Some("emmanuel"), None));
        assert!(
            may_answer("arlene", Some("emmanuel"), Some("emmanuel")),
            "the main member"
        );
        assert!(!may_answer("emmanuel", Some("arlene"), Some("emmanuel")));
        assert!(
            !may_answer("emmanuel", None, Some("emmanuel")),
            "an unattributed device, the asking dashboard included, never answers"
        );
    }

    #[test]
    fn only_the_members_dashboards_unseen_for_a_week_retire() {
        let now = at("2026-12-17T01:00:00Z");
        let row = |id: &str, owner: Option<&str>, seen: Option<&str>| DashboardRow {
            id: id.into(),
            profile_id: owner.map(str::to_string),
            last_seen: seen.map(at),
        };
        let rows = [
            row("new", None, Some("2026-12-17T00:59:00Z")),
            row("old", Some("emmanuel"), Some("2026-12-01T10:00:00Z")),
            row("in-use", Some("emmanuel"), Some("2026-12-16T06:38:02Z")),
            row("never-seen", Some("emmanuel"), None),
            row("arlenes", Some("arlene"), Some("2026-11-01T10:00:00Z")),
        ];
        assert_eq!(
            dashboards_to_retire(&rows, "new", "emmanuel", now),
            vec!["old".to_string(), "never-seen".to_string()]
        );
    }
}
