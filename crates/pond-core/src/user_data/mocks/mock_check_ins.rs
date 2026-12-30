//! In-memory [`CheckInRepository`], ordered as the SQLite adapter orders.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};

use crate::shared::domain::todo::Tz;
use crate::user_data::domain::check_in::{CheckIn, CheckInPlan};
use crate::user_data::ports::check_ins::CheckInRepository;

#[derive(Default)]
pub struct InMemoryCheckInRepository {
    plans: Mutex<HashMap<String, CheckInPlan>>,
    entries: Mutex<Vec<CheckIn>>,
    unreadable: Mutex<Option<String>>,
}

impl InMemoryCheckInRepository {
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes [`CheckInRepository::on_day`] fail for one member, as a busy database does.
    pub fn fail_answers_of(&self, profile_id: Option<&str>) {
        *self.unreadable.lock().unwrap() = profile_id.map(str::to_string);
    }
}

#[async_trait]
impl CheckInRepository for InMemoryCheckInRepository {
    async fn plan(&self, profile_id: &str) -> Result<CheckInPlan> {
        let plans = self.plans.lock().unwrap();
        Ok(plans
            .get(profile_id)
            .cloned()
            .unwrap_or_else(|| CheckInPlan::off(profile_id)))
    }

    async fn save_plan(&self, plan: &CheckInPlan) -> Result<CheckInPlan> {
        let mut plans = self.plans.lock().unwrap();
        let mut kept = plan.clone();
        if let Some(held) = plans.get(&plan.profile_id).filter(|h| h.asks_when(plan)) {
            kept.next_at = held.next_at;
        }
        plans.insert(plan.profile_id.clone(), kept.clone());
        Ok(kept)
    }

    async fn due_plans(&self, now: DateTime<Utc>, tz: Tz) -> Result<Vec<CheckInPlan>> {
        let plans = self.plans.lock().unwrap();
        let mut due: Vec<CheckInPlan> = plans
            .values()
            .filter(|p| p.on && p.next_at.is_some_and(|t| t <= now || p.zone != tz.name()))
            .cloned()
            .collect();
        due.sort_by(|a, b| a.profile_id.cmp(&b.profile_id));
        Ok(due)
    }

    async fn move_on(
        &self,
        profile_id: &str,
        was: DateTime<Utc>,
        next: Option<DateTime<Utc>>,
        tz: Tz,
    ) -> Result<bool> {
        let mut plans = self.plans.lock().unwrap();
        match plans.get_mut(profile_id) {
            Some(plan) if plan.on && plan.next_at == Some(was) => {
                plan.next_at = next;
                plan.zone = tz.name().to_string();
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn save(&self, entry: &CheckIn) -> Result<CheckIn> {
        let mut entries = self.entries.lock().unwrap();
        let held = entries
            .iter_mut()
            .find(|e| e.profile_id == entry.profile_id && e.asked_on == entry.asked_on);
        Ok(match held {
            Some(held) => {
                *held = CheckIn {
                    id: held.id.clone(),
                    created_at: held.created_at,
                    ..entry.clone()
                };
                held.clone()
            }
            None => {
                entries.push(entry.clone());
                entry.clone()
            }
        })
    }

    async fn on_day(&self, profile_id: &str, day: NaiveDate) -> Result<Option<CheckIn>> {
        if self.unreadable.lock().unwrap().as_deref() == Some(profile_id) {
            anyhow::bail!("database is locked");
        }
        let entries = self.entries.lock().unwrap();
        Ok(entries
            .iter()
            .find(|e| e.profile_id == profile_id && e.asked_on == day)
            .cloned())
    }

    async fn list(
        &self,
        profile_id: &str,
        from: NaiveDate,
        until: NaiveDate,
    ) -> Result<Vec<CheckIn>> {
        let entries = self.entries.lock().unwrap();
        let mut found: Vec<CheckIn> = entries
            .iter()
            .filter(|e| e.profile_id == profile_id && e.asked_on >= from && e.asked_on < until)
            .cloned()
            .collect();
        found.sort_by_key(|e| std::cmp::Reverse(e.asked_on));
        Ok(found)
    }

    async fn delete(&self, profile_id: &str, id: &str) -> Result<bool> {
        let mut entries = self.entries.lock().unwrap();
        let held = entries.len();
        entries.retain(|e| !(e.profile_id == profile_id && e.id == id));
        Ok(entries.len() < held)
    }

    async fn delete_all(&self, profile_id: &str) -> Result<u64> {
        let mut entries = self.entries.lock().unwrap();
        let held = entries.len();
        entries.retain(|e| e.profile_id != profile_id);
        Ok((held - entries.len()) as u64)
    }
}
