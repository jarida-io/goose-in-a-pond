//! SQLite-backed [`CheckInRepository`] over `check_in_plans` and `check_ins`. A question is a
//! column of its own, NULL when the member skipped it. Every statement on an answer names its
//! member, and no error quotes one.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use sqlx::sqlite::SqliteRow;
use sqlx::{Pool, Row, Sqlite};

use pond_core::shared::domain::todo::{Every, Tz};
use pond_core::user_data::domain::check_in::{CheckIn, CheckInPlan, CheckInQuestion};
use pond_core::user_data::ports::check_ins::CheckInRepository;

use crate::sqlite_rows::{
    flag_in, json_in, json_of, maybe_stamp, maybe_time_of, stamp, time_of, word_in,
};

pub struct SqliteCheckInRepository {
    pool: Pool<Sqlite>,
}

impl SqliteCheckInRepository {
    pub fn new(pool: Pool<Sqlite>) -> Self {
        Self { pool }
    }
}

const PLAN_COLUMNS: &str =
    "profile_id, enabled, every, at, days_json, questions_json, next_at, zone";
const COLUMNS: &str =
    "id, profile_id, asked_on, sleep, energy, mood, pain, note, created_at, updated_at";

const DAY: &str = "%Y-%m-%d";
const CLOCK: &str = "%H:%M:%S";

fn day(on: NaiveDate) -> String {
    on.format(DAY).to_string()
}

fn plan_of(row: &SqliteRow) -> Result<CheckInPlan> {
    let at: String = row.try_get("at")?;
    Ok(CheckInPlan {
        profile_id: row.try_get("profile_id")?,
        on: flag_in(row, "enabled")?,
        every: word_in(row, "every", Every::parse)?,
        at: NaiveTime::parse_from_str(&at, CLOCK)
            .with_context(|| format!("unreadable check-in time {at:?}"))?,
        days: json_in(row, "days_json")?,
        questions: json_in(row, "questions_json")?,
        next_at: maybe_time_of(row, "next_at")?,
        zone: row.try_get("zone")?,
    })
}

fn entry_of(row: &SqliteRow) -> Result<CheckIn> {
    let asked_on: String = row.try_get("asked_on")?;
    let mut answers = BTreeMap::new();
    for question in CheckInQuestion::ALL {
        if let Some(answer) = row.try_get::<Option<u8>, _>(question.as_str())? {
            answers.insert(question, answer);
        }
    }
    Ok(CheckIn {
        id: row.try_get("id")?,
        profile_id: row.try_get("profile_id")?,
        asked_on: NaiveDate::parse_from_str(&asked_on, DAY)
            .with_context(|| format!("unreadable check-in day {asked_on:?}"))?,
        answers,
        note: row.try_get("note")?,
        created_at: time_of(row, "created_at")?,
        updated_at: time_of(row, "updated_at")?,
    })
}

#[async_trait]
impl CheckInRepository for SqliteCheckInRepository {
    async fn plan(&self, profile_id: &str) -> Result<CheckInPlan> {
        let row = sqlx::query(&format!(
            "SELECT {PLAN_COLUMNS} FROM check_in_plans WHERE profile_id = ?"
        ))
        .bind(profile_id)
        .fetch_optional(&self.pool)
        .await
        .context("read a member's check-in plan")?;
        row.as_ref()
            .map_or_else(|| Ok(CheckInPlan::off(profile_id)), plan_of)
    }

    async fn save_plan(&self, plan: &CheckInPlan) -> Result<CheckInPlan> {
        // One statement, so the clock cannot move the plan on between a read and this write. The
        // comparison is `CheckInPlan::asks_when`.
        let row = sqlx::query(&format!(
            "INSERT INTO check_in_plans ({PLAN_COLUMNS}, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(profile_id) DO UPDATE SET \
                 next_at = CASE WHEN enabled = excluded.enabled AND every = excluded.every \
                         AND at = excluded.at AND days_json = excluded.days_json \
                         AND zone = excluded.zone \
                     THEN next_at ELSE excluded.next_at END, \
                 enabled = excluded.enabled, every = excluded.every, at = excluded.at, \
                 days_json = excluded.days_json, questions_json = excluded.questions_json, \
                 zone = excluded.zone, updated_at = excluded.updated_at \
             RETURNING {PLAN_COLUMNS}"
        ))
        .bind(&plan.profile_id)
        .bind(plan.on)
        .bind(plan.every.as_str())
        .bind(plan.at.format(CLOCK).to_string())
        .bind(json_of(&plan.days)?)
        .bind(json_of(&plan.questions)?)
        .bind(maybe_stamp(plan.next_at))
        .bind(&plan.zone)
        .bind(stamp(Utc::now()))
        .fetch_one(&self.pool)
        .await
        .context("save a member's check-in plan")?;
        plan_of(&row)
    }

    async fn due_plans(&self, now: DateTime<Utc>, tz: Tz) -> Result<Vec<CheckInPlan>> {
        let rows = sqlx::query(&format!(
            "SELECT {PLAN_COLUMNS} FROM check_in_plans \
             WHERE enabled = 1 AND next_at IS NOT NULL AND (next_at <= ? OR zone <> ?) \
             ORDER BY profile_id"
        ))
        .bind(stamp(now))
        .bind(tz.name())
        .fetch_all(&self.pool)
        .await
        .context("list the check-ins that are due")?;
        rows.iter().map(plan_of).collect()
    }

    async fn move_on(
        &self,
        profile_id: &str,
        was: DateTime<Utc>,
        next: Option<DateTime<Utc>>,
        tz: Tz,
    ) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE check_in_plans SET next_at = ?, zone = ? \
             WHERE profile_id = ? AND enabled = 1 AND next_at = ?",
        )
        .bind(maybe_stamp(next))
        .bind(tz.name())
        .bind(profile_id)
        .bind(stamp(was))
        .execute(&self.pool)
        .await
        .context("move a check-in on to its next time")?;
        Ok(done.rows_affected() > 0)
    }

    async fn save(&self, entry: &CheckIn) -> Result<CheckIn> {
        let answer = |question| entry.answers.get(&question).copied();
        let row = sqlx::query(&format!(
            "INSERT INTO check_ins ({COLUMNS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(profile_id, asked_on) DO UPDATE SET sleep = excluded.sleep, \
                 energy = excluded.energy, mood = excluded.mood, pain = excluded.pain, \
                 note = excluded.note, updated_at = excluded.updated_at \
             RETURNING {COLUMNS}"
        ))
        .bind(&entry.id)
        .bind(&entry.profile_id)
        .bind(day(entry.asked_on))
        .bind(answer(CheckInQuestion::Sleep))
        .bind(answer(CheckInQuestion::Energy))
        .bind(answer(CheckInQuestion::Mood))
        .bind(answer(CheckInQuestion::Pain))
        .bind(&entry.note)
        .bind(stamp(entry.created_at))
        .bind(stamp(entry.updated_at))
        .fetch_one(&self.pool)
        .await
        .context("save a member's check-in")?;
        entry_of(&row)
    }

    async fn on_day(&self, profile_id: &str, on: NaiveDate) -> Result<Option<CheckIn>> {
        let row = sqlx::query(&format!(
            "SELECT {COLUMNS} FROM check_ins WHERE profile_id = ? AND asked_on = ?"
        ))
        .bind(profile_id)
        .bind(day(on))
        .fetch_optional(&self.pool)
        .await
        .context("read a member's check-in")?;
        row.as_ref().map(entry_of).transpose()
    }

    async fn list(
        &self,
        profile_id: &str,
        from: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<CheckIn>> {
        let rows = sqlx::query(&format!(
            "SELECT {COLUMNS} FROM check_ins \
             WHERE profile_id = ? AND asked_on >= ? AND asked_on < ? ORDER BY asked_on DESC"
        ))
        .bind(profile_id)
        .bind(day(from))
        .bind(day(until))
        .fetch_all(&self.pool)
        .await
        .context("list a member's check-ins")?;
        rows.iter().map(entry_of).collect()
    }

    async fn delete(&self, profile_id: &str, id: &str) -> Result<bool> {
        let done = sqlx::query("DELETE FROM check_ins WHERE profile_id = ? AND id = ?")
            .bind(profile_id)
            .bind(id)
            .execute(&self.pool)
            .await
            .context("delete a member's check-in")?;
        Ok(done.rows_affected() > 0)
    }

    async fn delete_all(&self, profile_id: &str) -> Result<u64> {
        let done = sqlx::query("DELETE FROM check_ins WHERE profile_id = ?")
            .bind(profile_id)
            .execute(&self.pool)
            .await
            .context("delete a member's check-ins")?;
        Ok(done.rows_affected())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite_rows::testing::{noon, pool};
    use chrono::Duration;
    use pond_core::user_data::domain::ledger::month_bounds;
    use pond_core::user_data::mocks::mock_check_ins::InMemoryCheckInRepository;

    const HERE: Tz = Tz::Africa__Nairobi;

    fn on(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap()
    }

    fn entry(member: &str, on: NaiveDate, sleep: u8, note: Option<&str>) -> CheckIn {
        let answers = [(CheckInQuestion::Sleep, sleep)].into_iter().collect();
        CheckIn::new(member, on, answers, note, noon()).unwrap()
    }

    async fn sqlite() -> SqliteCheckInRepository {
        SqliteCheckInRepository::new(pool().await)
    }

    async fn a_plan_is_kept_and_moves_on_once(repo: &dyn CheckInRepository) {
        assert_eq!(repo.plan("liz").await.unwrap(), CheckInPlan::off("liz"));
        let questions = ["sleep".to_string(), "pain".to_string()];
        let mut plan = CheckInPlan::new("liz", true, "week", "19:30", &[1, 4], &questions).unwrap();
        plan.next_at = Some(noon());
        plan.zone = HERE.name().to_string();
        assert_eq!(repo.save_plan(&plan).await.unwrap(), plan);
        assert_eq!(repo.plan("liz").await.unwrap(), plan);

        let early = noon() - Duration::seconds(1);
        assert!(repo.due_plans(early, HERE).await.unwrap().is_empty());
        assert_eq!(repo.due_plans(noon(), HERE).await.unwrap(), [plan.clone()]);
        let next = Some(noon() + Duration::days(3));
        assert!(repo.move_on("liz", noon(), next, HERE).await.unwrap());
        assert!(
            !repo.move_on("liz", noon(), next, HERE).await.unwrap(),
            "twice"
        );
        assert!(repo.due_plans(noon(), HERE).await.unwrap().is_empty());
        assert_eq!(repo.plan("liz").await.unwrap().next_at, next);

        plan.on = false;
        plan.next_at = None;
        repo.save_plan(&plan).await.unwrap();
        assert!(
            repo.due_plans(noon(), HERE).await.unwrap().is_empty(),
            "off"
        );
        assert!(
            !repo.move_on("liz", noon(), next, HERE).await.unwrap(),
            "off"
        );
    }

    /// Only a change to when the member is asked gives the plan another next time.
    async fn a_plan_keeps_its_time_until_its_times_change(repo: &dyn CheckInRepository) {
        let plan = |at: &str, question: &str, next_at: DateTime<Utc>| CheckInPlan {
            next_at: Some(next_at),
            zone: HERE.name().to_string(),
            ..CheckInPlan::new("liz", true, "day", at, &[], &[question.into()]).unwrap()
        };
        let later = noon() + Duration::days(1);
        repo.save_plan(&plan("20:00", "sleep", noon()))
            .await
            .unwrap();
        let kept = repo.save_plan(&plan("20:00", "mood", later)).await.unwrap();
        assert_eq!(kept.next_at, Some(noon()));
        assert_eq!(kept.questions, [CheckInQuestion::Mood]);
        assert_eq!(repo.plan("liz").await.unwrap(), kept);
        let moved = repo.save_plan(&plan("21:00", "mood", later)).await.unwrap();
        assert_eq!(moved.next_at, Some(later));

        // A household that moved: due early to be timed again, and then only when its time comes.
        let away = Tz::America__New_York;
        assert_eq!(repo.due_plans(noon(), away).await.unwrap(), [moved]);
        let there = Some(later + Duration::hours(8));
        assert!(repo.move_on("liz", later, there, away).await.unwrap());
        assert!(repo.due_plans(noon(), away).await.unwrap().is_empty());
        assert_eq!(repo.plan("liz").await.unwrap().zone, away.name());
    }

    async fn a_day_has_one_entry_and_a_month_reads_newest_first(repo: &dyn CheckInRepository) {
        let first = repo
            .save(&entry("liz", on(3), 2, Some("up late")))
            .await
            .unwrap();
        let mut again = entry("liz", on(3), 4, None);
        again.created_at = noon() + Duration::hours(1);
        again.updated_at = again.created_at;
        let kept = repo.save(&again).await.unwrap();
        assert_eq!((&kept.id, kept.created_at), (&first.id, first.created_at));
        assert_eq!(kept.updated_at, again.updated_at);
        assert_eq!((&kept.answers, &kept.note), (&again.answers, &None));
        assert_eq!(repo.on_day("liz", on(3)).await.unwrap(), Some(kept.clone()));

        let last = repo.save(&entry("liz", on(30), 5, None)).await.unwrap();
        let (from, until) = month_bounds("2026-11").unwrap();
        for outside in [from - Duration::days(1), until] {
            repo.save(&entry("liz", outside, 1, None)).await.unwrap();
        }
        let november = repo.list("liz", from, until).await.unwrap();
        assert_eq!(november, [last, kept]);
    }

    async fn no_member_reads_or_deletes_anothers(repo: &dyn CheckInRepository) {
        let mine = repo.save(&entry("jerry", on(3), 2, None)).await.unwrap();
        let theirs = repo.save(&entry("liz", on(3), 5, None)).await.unwrap();
        assert_ne!(mine.id, theirs.id);
        let (from, until) = month_bounds("2026-11").unwrap();
        let seen = repo.list("jerry", from, until).await.unwrap();
        assert_eq!(seen, std::slice::from_ref(&mine));
        assert!(!repo.delete("liz", &mine.id).await.unwrap());
        assert_eq!(repo.delete_all("liz").await.unwrap(), 1);
        assert!(repo.list("liz", from, until).await.unwrap().is_empty());
        assert_eq!(
            repo.on_day("jerry", on(3)).await.unwrap(),
            Some(mine.clone())
        );
        assert!(repo.delete("jerry", &mine.id).await.unwrap());
        assert_eq!(repo.on_day("jerry", on(3)).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_check_in_plan_is_kept_and_moves_on_once() {
        a_plan_is_kept_and_moves_on_once(&sqlite().await).await;
        a_plan_is_kept_and_moves_on_once(&InMemoryCheckInRepository::new()).await;
    }

    #[tokio::test]
    async fn a_check_in_plan_keeps_its_time_until_its_times_change() {
        a_plan_keeps_its_time_until_its_times_change(&sqlite().await).await;
        a_plan_keeps_its_time_until_its_times_change(&InMemoryCheckInRepository::new()).await;
    }

    #[tokio::test]
    async fn a_day_has_one_check_in_and_a_month_reads_newest_first() {
        a_day_has_one_entry_and_a_month_reads_newest_first(&sqlite().await).await;
        a_day_has_one_entry_and_a_month_reads_newest_first(&InMemoryCheckInRepository::new()).await;
    }

    #[tokio::test]
    async fn no_member_reads_or_deletes_anothers_check_ins() {
        no_member_reads_or_deletes_anothers(&sqlite().await).await;
        no_member_reads_or_deletes_anothers(&InMemoryCheckInRepository::new()).await;
    }

    #[tokio::test]
    async fn a_removed_members_check_ins_go_with_them() {
        let pool = pool().await;
        let repo = SqliteCheckInRepository::new(pool.clone());
        repo.save_plan(&CheckInPlan::off("liz")).await.unwrap();
        repo.save(&entry("liz", on(3), 2, None)).await.unwrap();
        repo.save(&entry("jerry", on(3), 2, None)).await.unwrap();
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("DELETE FROM profiles WHERE id = 'liz'")
            .execute(&pool)
            .await
            .unwrap();
        for (table, left) in [("check_in_plans", 0_i64), ("check_ins", 1)] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(count, left, "{table}");
        }
    }
}
