//! One pass over the health check-ins that are due: each member whose time has come is asked on
//! their own phones. No model runs, nothing is said in the room, and the notice names no topic.

use std::sync::Arc;

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};

use crate::mcp::domain::notice_delivery::{marked, QUIET_PASS_KEY};
use crate::mcp::ports::notification::{MemberDelivery, MemberNotifier, Notification, OpenScreen};
use crate::shared::domain::todo::{rfc3339, Tz};
use crate::user_data::domain::check_in::{CheckInPlan, LATE_AFTER_MINUTES};
use crate::user_data::ports::check_ins::CheckInRepository;

/// What one pass did, for the runner's log: counts, never whom or what.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AskReport {
    pub asked: usize,
    pub answered_already: usize,
    pub late: usize,
    pub undelivered: usize,
    /// Given a new time because the household's timezone changed.
    pub retimed: usize,
    /// Not read or not moved on; tried again on the next pass.
    pub failed: usize,
}

pub struct CheckInAsker {
    check_ins: Arc<dyn CheckInRepository>,
    notifier: Arc<dyn MemberNotifier>,
}

impl CheckInAsker {
    pub fn new(check_ins: Arc<dyn CheckInRepository>, notifier: Arc<dyn MemberNotifier>) -> Self {
        Self {
            check_ins,
            notifier,
        }
    }

    /// Asks every member whose time has come by `now`, counting days in `tz`. One member's error
    /// holds nobody else up; theirs is tried again on the next pass.
    pub async fn pass(&self, now: DateTime<Utc>, tz: Tz) -> Result<AskReport> {
        let mut report = AskReport::default();
        for plan in self.check_ins.due_plans(now, tz).await? {
            if let Err(error) = self.ask(&plan, now, tz, &mut report).await {
                tracing::warn!(kind = "check_in_not_asked", %error, "a member's check-in could not be read or moved on");
                report.failed += 1;
            }
        }
        Ok(report)
    }

    async fn ask(
        &self,
        plan: &CheckInPlan,
        now: DateTime<Utc>,
        tz: Tz,
        report: &mut AskReport,
    ) -> Result<()> {
        let Some(due) = plan.next_at else {
            return Ok(());
        };
        let member = &plan.profile_id;
        let day = |at: DateTime<Utc>| at.with_timezone(&tz).date_naive();
        let answered = self.check_ins.on_day(member, day(due)).await?.is_some();
        // Moved on before anything is sent: a Pond that stops here asks once too few, never twice.
        let next = plan.next_after(now, tz);
        if !self.check_ins.move_on(member, due, next, tz).await? {
            return Ok(());
        }
        // The household's timezone changed. That time was the old zone's; the next one is right.
        if plan.zone != tz.name() {
            report.retimed += 1;
            return Ok(());
        }
        // Past midnight the screen would open on a day the question was not about.
        if now - due > Duration::minutes(LATE_AFTER_MINUTES) || day(now) != day(due) {
            report.late += 1;
            return Ok(());
        }
        if answered {
            report.answered_already += 1;
            return Ok(());
        }
        match self.notifier.notify_member(member, notice(now)).await {
            MemberDelivery::Reached(_) => report.asked += 1,
            MemberDelivery::NoPhone => {
                tracing::warn!(
                    kind = "check_in_not_sent",
                    "a member's check-in was due and they have no paired phone"
                );
                report.undelivered += 1;
            }
            MemberDelivery::Failed(error) => {
                tracing::warn!(kind = "check_in_not_sent", %error, "a member's check-in was not sent");
                report.undelivered += 1;
            }
        }
        Ok(())
    }
}

/// The notice. It shows on a lock screen and stays in the notice history, so it says neither
/// that this is about health nor what is asked. The member picked its time, so quiet hours do
/// not hold it, and it is never read out in the room.
fn notice(now: DateTime<Utc>) -> Notification {
    Notification {
        id: format!("question-{}", uuid::Uuid::new_v4()),
        target: String::new(),
        category: "action_required".to_string(),
        title: "Goose has a question for you".to_string(),
        body: "Open Goose to answer.".to_string(),
        timestamp: rfc3339(now),
        data: marked(Some(OpenScreen::CheckIn.data()), QUIET_PASS_KEY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::domain::notice_delivery::SPEAK_IF_UNFETCHED_KEY;
    use crate::mcp::mocks::mock_member_notifier::MockMemberNotifier;
    use crate::user_data::domain::check_in::{CheckIn, CheckInQuestion};
    use crate::user_data::mocks::mock_check_ins::InMemoryCheckInRepository;

    const NAIROBI: Tz = chrono_tz::Africa::Nairobi;

    fn at(raw: &str) -> DateTime<Utc> {
        raw.parse().unwrap()
    }

    /// Ada is asked at 20:00 in Nairobi, 17:00 UTC.
    async fn asked_daily(check_ins: &InMemoryCheckInRepository, on: bool) {
        let plan = CheckInPlan::new("ada", on, "day", "20:00", &[], &["sleep".into()])
            .unwrap()
            .scheduled(at("2026-12-23T12:00:00Z"), NAIROBI);
        check_ins.save_plan(&plan).await.unwrap();
    }

    async fn rig(
        on: bool,
    ) -> (
        Arc<InMemoryCheckInRepository>,
        Arc<MockMemberNotifier>,
        CheckInAsker,
    ) {
        let check_ins = Arc::new(InMemoryCheckInRepository::new());
        asked_daily(&check_ins, on).await;
        let notifier = Arc::new(MockMemberNotifier::new().with_devices("ada", &["ada-phone"]));
        let asker = CheckInAsker::new(check_ins.clone(), notifier.clone());
        (check_ins, notifier, asker)
    }

    #[tokio::test]
    async fn a_member_is_asked_once_at_their_time_and_again_the_next_day() {
        let (_, notifier, asker) = rig(true).await;
        let mut asked = Vec::new();
        for now in [
            "2026-12-23T16:59:30Z",
            "2026-12-23T17:00:00Z",
            "2026-12-23T17:00:30Z",
            "2026-12-24T17:00:10Z",
        ] {
            asked.push(asker.pass(at(now), NAIROBI).await.unwrap().asked);
        }
        assert_eq!(asked, [0, 1, 0, 1]);
        assert!(notifier.sent().iter().all(|(member, _)| member == "ada"));
    }

    #[tokio::test]
    async fn nobody_who_left_it_off_is_asked() {
        let (_, notifier, asker) = rig(false).await;
        let report = asker
            .pass(at("2026-12-23T17:00:00Z"), NAIROBI)
            .await
            .unwrap();
        assert_eq!(report, AskReport::default());
        assert!(notifier.sent().is_empty());
    }

    #[tokio::test]
    async fn a_member_who_answered_today_already_is_not_asked() {
        let (check_ins, notifier, asker) = rig(true).await;
        // 21:30 UTC on the 22nd is already the 23rd in Nairobi.
        let now = at("2026-12-22T21:30:00Z");
        let today = now.with_timezone(&NAIROBI).date_naive();
        let answers = [(CheckInQuestion::Sleep, 4)].into_iter().collect();
        let entry = CheckIn::new("ada", today, answers, None, now).unwrap();
        check_ins.save(&entry).await.unwrap();
        let report = asker
            .pass(at("2026-12-23T17:00:00Z"), NAIROBI)
            .await
            .unwrap();
        assert_eq!((report.asked, report.answered_already), (0, 1));
        assert!(notifier.sent().is_empty());
    }

    #[tokio::test]
    async fn a_check_in_missed_by_hours_is_skipped_to_the_next_one() {
        let (check_ins, notifier, asker) = rig(true).await;
        let report = asker
            .pass(at("2026-12-24T05:00:00Z"), NAIROBI)
            .await
            .unwrap();
        assert_eq!((report.asked, report.late), (0, 1));
        assert!(notifier.sent().is_empty());
        let next = check_ins.plan("ada").await.unwrap().next_at;
        assert_eq!(next, Some(at("2026-12-24T17:00:00Z")));
    }

    #[tokio::test]
    async fn a_late_evenings_question_is_not_asked_after_midnight() {
        let (check_ins, notifier, asker) = rig(true).await;
        let plan = CheckInPlan::new("ada", true, "day", "23:30", &[], &["sleep".into()])
            .unwrap()
            .scheduled(at("2026-12-23T12:00:00Z"), NAIROBI);
        check_ins.save_plan(&plan).await.unwrap();
        // 00:20 on the 24th in Nairobi, fifty minutes late.
        let report = asker
            .pass(at("2026-12-23T21:20:00Z"), NAIROBI)
            .await
            .unwrap();
        assert_eq!((report.asked, report.late), (0, 1));
        assert!(notifier.sent().is_empty());
        let next = check_ins.plan("ada").await.unwrap().next_at;
        assert_eq!(next, Some(at("2026-12-24T20:30:00Z")));
    }

    #[tokio::test]
    async fn a_household_that_changes_its_timezone_is_asked_at_the_new_hour() {
        let (check_ins, notifier, asker) = rig(true).await;
        let new_york = chrono_tz::America::New_York;
        // Noon in New York is 20:00 in Nairobi, when the old zone would have asked.
        let report = asker
            .pass(at("2026-12-23T17:00:00Z"), new_york)
            .await
            .unwrap();
        assert_eq!((report.asked, report.retimed), (0, 1));
        assert!(notifier.sent().is_empty());
        let evening = at("2026-12-24T01:00:00Z");
        assert_eq!(check_ins.plan("ada").await.unwrap().next_at, Some(evening));
        assert_eq!(asker.pass(evening, new_york).await.unwrap().asked, 1);
    }

    #[tokio::test]
    async fn one_members_unreadable_answers_hold_nobody_else_up() {
        let (check_ins, notifier, asker) = rig(true).await;
        let mut plan = check_ins.plan("ada").await.unwrap();
        plan.profile_id = "aaron".into();
        check_ins.save_plan(&plan).await.unwrap();
        check_ins.fail_answers_of(Some("aaron"));
        let due = at("2026-12-23T17:00:00Z");
        let report = asker.pass(due, NAIROBI).await.unwrap();
        assert_eq!((report.asked, report.failed), (1, 1));
        assert_eq!(notifier.sent().len(), 1);

        check_ins.fail_answers_of(None);
        let soon = due + Duration::seconds(30);
        asker.pass(soon, NAIROBI).await.unwrap();
        assert_eq!(notifier.sent()[1].0, "aaron", "asked once it can be read");
    }

    #[tokio::test]
    async fn a_plan_changed_since_it_was_read_is_left_alone() {
        let (check_ins, notifier, asker) = rig(true).await;
        let read = check_ins.plan("ada").await.unwrap();
        asked_daily(&check_ins, false).await;
        let mut report = AskReport::default();
        let now = at("2026-12-23T17:00:00Z");
        asker.ask(&read, now, NAIROBI, &mut report).await.unwrap();
        assert_eq!(report, AskReport::default());
        assert!(notifier.sent().is_empty());
        assert_eq!(check_ins.plan("ada").await.unwrap().next_at, None);
    }

    #[tokio::test]
    async fn one_member_without_a_phone_does_not_stop_the_others() {
        let (check_ins, notifier, asker) = rig(true).await;
        let mut plan = check_ins.plan("ada").await.unwrap();
        plan.profile_id = "aaron".into();
        check_ins.save_plan(&plan).await.unwrap();
        let report = asker
            .pass(at("2026-12-23T17:00:00Z"), NAIROBI)
            .await
            .unwrap();
        assert_eq!((report.asked, report.undelivered), (1, 1));
        assert_eq!(notifier.sent().len(), 2);
    }

    #[test]
    fn the_notice_gives_nothing_away_and_is_never_read_out() {
        let notice = notice(at("2026-12-23T17:00:00Z"));
        let words = format!("{} {} {}", notice.id, notice.title, notice.body).to_lowercase();
        let topics = CheckInQuestion::ALL.map(CheckInQuestion::as_str);
        for telling in topics.into_iter().chain(["health", "check"]) {
            assert!(!words.contains(telling), "{words} says {telling}");
        }
        let data = notice.data.unwrap();
        assert_eq!(data["open"], "check_in");
        assert_eq!(data[QUIET_PASS_KEY], true);
        assert!(data.get(SPEAK_IF_UNFETCHED_KEY).is_none(), "{data}");
    }
}
