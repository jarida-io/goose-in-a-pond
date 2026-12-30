//! Health check-ins under `/me`: when the member is asked, what they answered, and how it went
//! over a week and a month. Stricter than the other `/me` routes: only a phone linked to the
//! member is served, so a guest's phone and a shared screen read nothing even where one person
//! lives alone. No log line here says what was asked or answered.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::{
    extract::{
        rejection::{JsonRejection, QueryRejection},
        Path, Query, State,
    },
    http::StatusCode,
    routing::{delete, get, put},
    Extension, Json, Router,
};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use pond_core::security::domain::proven_device::DeviceRung;
use pond_core::security::ports::policy::Principal;
use pond_core::shared::domain::todo::{rfc3339, zone, Tz};
use pond_core::user_data::domain::check_in::{
    trends, CheckIn, CheckInError, CheckInPlan, CheckInQuestion,
};
use pond_core::user_data::domain::ledger::month_bounds;

use crate::anchors::bad_body;
use crate::me::{caller_rung, failure, server_error, Failure};
use crate::AppState;

pub(crate) const SERVED: bool = true;

/// What a pairing calls the phone app. A dashboard may be linked to a member and still hang in
/// the hall.
const PHONE: &str = "gotg";
/// "This week" is today and the six days before it.
const WEEK_DAYS: i64 = 7;

pub(crate) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route(
            "/me/check-ins",
            get(read).post(answer).delete(delete_every_answer),
        )
        .route("/me/check-ins/plan", put(set_plan))
        .route("/me/check-ins/{id}", delete(delete_answer))
}

/// The member whose own phone is calling. Never guessed from who lives here.
async fn phones_member(
    state: &AppState,
    principal: Option<&Extension<Principal>>,
) -> Result<String, Failure> {
    let refused = |reason: &'static str, words: &str| {
        tracing::info!(
            target: "giap::trace",
            kind = "check_ins_refused",
            reason,
            "check-ins are only for a member's own phone"
        );
        (
            StatusCode::CONFLICT,
            Json(json!({"error": words, "reason": reason})),
        )
    };
    let (device, member) = match caller_rung(state, principal).await {
        (Some(device), DeviceRung::Member(member)) => (device, member),
        (_, DeviceRung::Unavailable(e)) => return Err(server_error(e)),
        _ => {
            return Err(refused(
                "not_linked",
                "who_are_you: this phone is not linked to a member yet",
            ))
        }
    };
    let row = state
        .device_registry
        .get_device(&device)
        .await
        .map_err(server_error)?;
    if row.is_none_or(|row| row.device_type != PHONE) {
        return Err(refused(
            "not_a_phone",
            "not_a_phone: check-ins are read and answered on your own phone",
        ));
    }
    Ok(member)
}

fn refused(error: CheckInError) -> Failure {
    failure(StatusCode::UNPROCESSABLE_ENTITY, error.to_string())
}

fn plan_view(plan: &CheckInPlan) -> Value {
    json!({
        "on": plan.on,
        "every": plan.every.as_str(),
        "at": plan.at.format("%H:%M").to_string(),
        "days": plan.days,
        "questions": plan.questions,
        "next_at": plan.next_at.map(rfc3339),
    })
}

/// The household's timezone, or an error: a plan timed in another would ask at the wrong hour.
async fn household_zone(state: &AppState) -> Result<Tz, Failure> {
    let settings = state.settings_repo.get().await.map_err(server_error)?;
    Ok(zone(&settings.timezone))
}

async fn today(state: &AppState, now: DateTime<Utc>) -> Result<NaiveDate, Failure> {
    let tz = household_zone(state).await?;
    Ok(now.with_timezone(&tz).date_naive())
}

#[derive(Debug, Deserialize)]
struct MonthQuery {
    month: Option<String>,
}

async fn read(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    query: Result<Query<MonthQuery>, QueryRejection>,
) -> Result<Json<Value>, Failure> {
    let member = phones_member(&state, principal.as_ref()).await?;
    let Query(query) = query
        .map_err(|rejection| failure(StatusCode::UNPROCESSABLE_ENTITY, rejection.body_text()))?;
    let today = today(&state, Utc::now()).await?;
    let month = query
        .month
        .map_or_else(|| today.format("%Y-%m").to_string(), |m| m.trim().into());
    let (from, until) = month_bounds(&month).ok_or_else(|| {
        failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "month must be a year and a month, such as 2026-11",
        )
    })?;
    let check_ins = &state.engine.check_ins;
    let plan = check_ins.plan(&member).await.map_err(server_error)?;
    let entries = check_ins
        .list(&member, from, until)
        .await
        .map_err(server_error)?;
    let tomorrow = today + Duration::days(1);
    let week = check_ins
        .list(&member, tomorrow - Duration::days(WEEK_DAYS), tomorrow)
        .await
        .map_err(server_error)?;
    let answered = |day: NaiveDate| {
        json!({
            "date": day,
            "entry": week.iter().find(|entry| entry.asked_on == day),
        })
    };
    Ok(Json(json!({
        "plan": plan_view(&plan),
        "questions": CheckInQuestion::ALL,
        "today": answered(today),
        "yesterday": answered(today - Duration::days(1)),
        "week": trends(&week),
        "month": from.format("%Y-%m").to_string(),
        "entries": entries,
        "trends": trends(&entries),
    })))
}

#[derive(Deserialize)]
struct PlanBody {
    on: bool,
    every: String,
    at: String,
    #[serde(default)]
    days: Vec<u32>,
    questions: Vec<String>,
}

async fn set_plan(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    body: Result<Json<PlanBody>, JsonRejection>,
) -> Result<Json<Value>, Failure> {
    let member = phones_member(&state, principal.as_ref()).await?;
    let Json(body) = body.map_err(bad_body)?;
    let plan = CheckInPlan::new(
        &member,
        body.on,
        &body.every,
        &body.at,
        &body.days,
        &body.questions,
    )
    .map_err(refused)?
    .scheduled(Utc::now(), household_zone(&state).await?);
    let plan = state
        .engine
        .check_ins
        .save_plan(&plan)
        .await
        .map_err(server_error)?;
    tracing::info!(
        target: "giap::trace",
        kind = "check_in_plan_saved",
        on = plan.on,
        "a member changed when they are asked"
    );
    Ok(Json(plan_view(&plan)))
}

#[derive(Deserialize)]
struct AnswerBody {
    /// The day answered for; today when left out.
    asked_on: Option<NaiveDate>,
    #[serde(default)]
    answers: BTreeMap<CheckInQuestion, u8>,
    note: Option<String>,
}

/// One entry a day: answering again replaces it. Yesterday stays open for whoever answers after
/// midnight.
async fn answer(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    body: Result<Json<AnswerBody>, JsonRejection>,
) -> Result<Json<CheckIn>, Failure> {
    let member = phones_member(&state, principal.as_ref()).await?;
    let Json(body) = body.map_err(bad_body)?;
    let now = Utc::now();
    let today = today(&state, now).await?;
    let asked_on = body.asked_on.unwrap_or(today);
    if asked_on != today && asked_on != today - Duration::days(1) {
        return Err(failure(
            StatusCode::UNPROCESSABLE_ENTITY,
            "a check-in is for today or yesterday",
        ));
    }
    let entry = CheckIn::new(&member, asked_on, body.answers, body.note.as_deref(), now)
        .map_err(refused)?;
    let kept = state
        .engine
        .check_ins
        .save(&entry)
        .await
        .map_err(server_error)?;
    tracing::info!(
        target: "giap::trace",
        kind = "check_in_saved",
        "a member answered their check-in"
    );
    Ok(Json(kept))
}

async fn delete_answer(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Path(id): Path<String>,
) -> Result<StatusCode, Failure> {
    let member = phones_member(&state, principal.as_ref()).await?;
    let gone = state
        .engine
        .check_ins
        .delete(&member, &id)
        .await
        .map_err(server_error)?;
    if !gone {
        return Err(failure(StatusCode::NOT_FOUND, "no such check-in of yours"));
    }
    tracing::info!(target: "giap::trace", kind = "check_ins_deleted", count = 1);
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes the answers and leaves the plan as it is.
async fn delete_every_answer(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
) -> Result<StatusCode, Failure> {
    let member = phones_member(&state, principal.as_ref()).await?;
    let count = state
        .engine
        .check_ins
        .delete_all(&member)
        .await
        .map_err(server_error)?;
    tracing::info!(target: "giap::trace", kind = "check_ins_deleted", count);
    Ok(StatusCode::NO_CONTENT)
}
