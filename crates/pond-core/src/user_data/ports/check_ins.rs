//! Where health check-ins are kept.

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};

use crate::shared::domain::todo::Tz;
use crate::user_data::domain::check_in::{CheckIn, CheckInPlan};

/// Every read and write of an answer is one member's. There is no read for a household, so none
/// can be written by mistake.
#[async_trait]
pub trait CheckInRepository: Send + Sync {
    /// The member's plan; [`CheckInPlan::off`] when they never made one.
    async fn plan(&self, profile_id: &str) -> Result<CheckInPlan>;

    /// Stores the plan and answers with it as kept. One that still asks at the same times keeps
    /// the next time it had: a question changed just after the hour loses nobody that day's ask.
    async fn save_plan(&self, plan: &CheckInPlan) -> Result<CheckInPlan>;

    /// Every plan whose time has come by `now`, and every one timed in a zone other than `tz`.
    async fn due_plans(&self, now: DateTime<Utc>, tz: Tz) -> Result<Vec<CheckInPlan>>;

    /// Moves a plan from `was` to its `next` time, worked out in `tz`; `false` when its time is no
    /// longer `was`, because the member changed it since it was read.
    async fn move_on(
        &self,
        profile_id: &str,
        was: DateTime<Utc>,
        next: Option<DateTime<Utc>>,
        tz: Tz,
    ) -> Result<bool>;

    /// Stores the entry in place of that day's, which keeps its id and when it was made.
    async fn save(&self, entry: &CheckIn) -> Result<CheckIn>;

    async fn on_day(&self, profile_id: &str, day: NaiveDate) -> Result<Option<CheckIn>>;

    /// The member's entries from `from` up to, not including, `until`, newest day first.
    async fn list(
        &self,
        profile_id: &str,
        from: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<CheckIn>>;

    /// `false` when the member has no entry by that id.
    async fn delete(&self, profile_id: &str, id: &str) -> Result<bool>;

    /// Deletes every entry of the member's and says how many; their plan stays.
    async fn delete_all(&self, profile_id: &str) -> Result<u64>;
}
