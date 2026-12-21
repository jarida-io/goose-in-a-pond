//! Schedule MCP server: repeating tasks, one-shot timers and world clock. Sensor rules live in
//! `giap-sensors`; `sensor_rule_summary` stays here because `list_schedules` renders them too.

use crate::format::with_receipt;
use crate::Dep;
use pond_core::security::ports::draft_authority::DraftAuthority;
use pond_core::shared::domain::when_repeats::{
    cron_in_words, looks_like_cron, repeat_from_words, six_field_cron, RepeatUnclear,
};
use pond_core::shared::services::turn_authority::TurnAuthorityRegistry;
use pond_core::user_data::domain::message_note::Receipt;
use pond_core::user_data::domain::schedule::{
    routine_summary, Schedule, SensorTriggerSpec, TaskKind, TriggerSourceKind, CRON_ONCE,
};
use pond_core::user_data::ports::scheduler::{
    CreateScheduleRequest, SchedulerPort, UpdateScheduleRequest,
};
use pond_core::user_data::ports::settings::SettingsRepository;
use pond_core::user_data::services::location::zone_from_place;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, ContentBlock, ErrorCode, ErrorData, Implementation, InitializeResult,
        ProtocolVersion, RequestMetaObject, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router, RoleServer, ServerHandler,
};
use schemars::JsonSchema;
use serde::Deserialize;
use std::sync::Arc;

// ── Parameter structs ──────────────────────────────────────────────────────

/// Parameters for a one-shot timer.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SetTimerParams {
    /// How long from now, in natural language: "10 minutes", "1h30m", "90s".
    #[serde(default)]
    pub duration: String,
    /// What to say or do when it fires. Defaults to announcing the timer.
    #[serde(default)]
    pub prompt: String,
    /// Label shown in the schedule list. Defaults to the duration.
    #[serde(default)]
    pub name: String,
    // Undescribed and without a default in the schema: the tool block is prefilled every turn.
    #[serde(default)]
    #[schemars(transform = no_default)]
    pub private: bool,
    /// Catch-all for unexpected fields the model sends.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

/// Parse a human duration ("10 min", "1h30m", "90 seconds"). Anything unreadable is `None`:
/// a timer set for the wrong moment is worse than a refused one.
pub fn parse_duration(text: &str) -> Option<chrono::Duration> {
    let lower = text.trim().to_lowercase();
    if lower.is_empty() {
        return None;
    }
    let mut total = chrono::Duration::zero();
    let mut found = false;
    let bytes: Vec<char> = lower.chars().collect();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // Other non-digits are skipped, but a skipped minus would turn "-5m" into five minutes.
        if i > 0 && bytes[i - 1] == '-' {
            return None;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let n: i64 = bytes[start..i].iter().collect::<String>().parse().ok()?;
        while i < bytes.len() && (bytes[i] == ' ' || bytes[i] == '-') {
            i += 1;
        }
        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let unit: String = bytes[unit_start..i].iter().collect();
        let seconds = match unit.as_str() {
            u if u.starts_with('h') => n * 3600,
            // "m" alone is minutes; "mo"/"month" is refused, not guessed.
            u if u.starts_with("min") || u == "m" => n * 60,
            u if u.starts_with('s') || u.is_empty() => n,
            _ => return None,
        };
        total = total + chrono::Duration::seconds(seconds);
        found = true;
    }
    if !found || total <= chrono::Duration::zero() {
        return None;
    }
    Some(total)
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ScheduleIdParam {
    #[serde(default)]
    pub id: String,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ScheduleActionParams {
    /// The schedule's name or id, from list_schedules.
    #[serde(default)]
    pub id: String,
    /// delete | pause | resume | run_now.
    #[serde(default)]
    pub action: String,
    /// Catch-all for unexpected fields the model sends.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct GetScheduleRunsParams {
    #[serde(default)]
    pub id: String,
    /// Max runs to return (default 10).
    pub limit: Option<u32>,
}

/// Create-or-change. `id` decides which.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ScheduleUpsertParams {
    /// To change an existing schedule: its name or id. Omit to create a new one.
    #[serde(default)]
    pub id: String,
    /// A short name for the list, e.g. "Morning news".
    pub name: Option<String>,
    /// How often and at what time, as a person says it: "every weekday at 7am", "every Monday
    /// and Thursday at 18:00", "every 2 hours", "on the 1st of every month at 9am".
    pub when: Option<String>,
    /// What Goose should do each time, written as a request to it.
    pub prompt: Option<String>,
    /// Only when they asked for another place's time: its city or zone. Default: their own.
    pub timezone: Option<String>,
    // Undescribed and without a default in the schema: the tool block is prefilled every turn.
    #[serde(default)]
    #[schemars(transform = no_default)]
    pub private: bool,
    /// Catch-all for unexpected fields the model sends; an old `cron` arrives here.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct WorldClockParams {
    /// Cities, countries or zones: "Tokyo", "New York", "UK". Default: the person's own.
    #[serde(alias = "timezones")]
    #[schemars(with = "Option<Vec<String>>")]
    pub places: Option<serde_json::Value>,
    /// Catch-all for unexpected fields the model sends.
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

/// A schedule's time as a person reads it: the repeat in words, a one-shot or a rule as itself.
fn when_in_words(cron: &str) -> String {
    match cron {
        CRON_ONCE => "once".to_string(),
        "@event" => "when its rule matches".to_string(),
        cron => cron_in_words(cron),
    }
}

fn clipped(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        let head: String = text.chars().take(max.saturating_sub(3)).collect();
        format!("{head}...")
    } else {
        text.to_string()
    }
}

/// The cron and the words for a repeat as it was sent: a person's words, or the cron
/// expression an older caller still sends.
fn repeat_said(said: &str, today: chrono::NaiveDate) -> Result<(String, String), RepeatUnclear> {
    if looks_like_cron(said) {
        let cron = six_field_cron(said);
        let words = cron_in_words(&cron);
        return Ok((cron, words));
    }
    repeat_from_words(said, today).map(|r| (r.to_cron(), r.in_words()))
}

fn kind_label(kind: &TaskKind) -> &'static str {
    match kind {
        TaskKind::AgentPrompt { .. } => "agent",
        TaskKind::Webhook { .. } => "webhook",
        TaskKind::SensorTrigger(_) => "sensor-rule",
        TaskKind::Routine { .. } => "routine",
        TaskKind::MemberReminder { .. } => "private-reminder",
    }
}

/// What kind of schedule it is, in the words the list is read in.
fn kind_words(kind: &TaskKind) -> &'static str {
    match kind {
        TaskKind::AgentPrompt { .. } => "Goose does a task",
        TaskKind::Webhook { .. } => "calls a web address",
        TaskKind::SensorTrigger(_) => "a sensor rule",
        TaskKind::Routine { .. } => "a routine",
        TaskKind::MemberReminder { .. } => PRIVATE_REMINDER,
    }
}

/// How every listing names a member's reminder: listings reach the whole household, and its own
/// label is drawn from its words.
const PRIVATE_REMINDER: &str = pond_core::user_data::domain::schedule::PRIVATE_REMINDER_LABEL;

fn shown_label(schedule: &Schedule) -> &str {
    match schedule.kind {
        TaskKind::MemberReminder { .. } => PRIVATE_REMINDER,
        _ => &schedule.label,
    }
}

/// Leaves a field's schema at its type: a `false` default the model never needs costs tokens.
fn no_default(schema: &mut schemars::Schema) {
    schema.remove("default");
}

fn status_label(schedule: &Schedule) -> &'static str {
    if schedule.currently_running {
        "running"
    } else if schedule.paused {
        "paused"
    } else {
        "active"
    }
}

/// Said to the person when a save failed for a reason that is the pond's, not theirs.
const COULD_NOT_SAVE: &str = "The Pond could not save it. Ask again in a moment.";
const HOW_OFTEN_UNCLEAR: &str = "I could not tell how often it should run.";

/// Said when a schedule's run tries to start a schedule, which would set itself off again.
const A_RUN_STARTS_NO_SCHEDULE: &str = "Nothing was started: this is a schedule's run, and a run \
     that starts a schedule sets it off again. To remind someone, just say the reminder.";

fn said(text: impl Into<String>) -> Result<CallToolResult, ErrorData> {
    Ok(CallToolResult::success(vec![ContentBlock::text(
        text.into(),
    )]))
}

// ── MCP server ─────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct ScheduleMcpServer {
    scheduler: Arc<dyn SchedulerPort>,
    settings_repo: Arc<dyn SettingsRepository + Send + Sync>,
    /// Who is speaking, for a reminder that is theirs alone.
    authority: Dep<dyn DraftAuthority>,
    /// Live turns by engine session; `None` reads the registry installed with the orchestrator.
    turns: Option<Arc<TurnAuthorityRegistry>>,
    tool_router: ToolRouter<Self>,
}

impl ScheduleMcpServer {
    pub fn with_speaker_authority(mut self, authority: Option<Arc<dyn DraftAuthority>>) -> Self {
        self.authority = Dep::Fixed(authority);
        self
    }

    /// What `prompt` runs as: the speaker's own reminder when `private`, else the household's.
    /// `Err` is the reply when the speaker can't be told apart.
    async fn prompt_kind(
        &self,
        meta: &RequestMetaObject,
        prompt: String,
        private: bool,
    ) -> Result<TaskKind, CallToolResult> {
        if !private {
            return Ok(TaskKind::AgentPrompt { prompt });
        }
        match crate::session_meta::speaking_member(self.authority.get(), meta).await {
            Ok(profile_id) => Ok(TaskKind::MemberReminder { profile_id, prompt }),
            Err(why) => Err(CallToolResult::success(vec![ContentBlock::text(format!(
                "Nothing was set: it was meant to be private, but {why}, so it could not be \
                 kept to one person. Ask whether it may be a household reminder instead."
            ))])),
        }
    }

    /// `Err` is the refusal when `schedule` is one member's reminder and the speaker is not them.
    async fn may_change(
        &self,
        meta: &RequestMetaObject,
        schedule: &Schedule,
    ) -> Result<(), CallToolResult> {
        let Some(owner) = schedule.kind.member() else {
            return Ok(());
        };
        match crate::session_meta::speaking_member(self.authority.get(), meta).await {
            Ok(speaker) if speaker == owner => Ok(()),
            _ => Err(CallToolResult::success(vec![ContentBlock::text(
                "Nothing was changed: that is someone's private reminder, and only they can \
                 change it.",
            )])),
        }
    }

    async fn home_zone(&self) -> String {
        self.settings_repo
            .get()
            .await
            .map(|s| s.timezone.clone())
            .unwrap_or_else(|_| "UTC".to_string())
    }

    /// The schedule a caller means: its id, its name, or words that describe only it ("the
    /// weekday morning weather one"), read against its name, what it does and when it runs.
    async fn find(&self, said_as: &str) -> Result<Schedule, String> {
        let wanted = said_as.trim();
        let tasks = self
            .scheduler
            .list_tasks()
            .await
            .map_err(|e| format!("Could not read the schedules: {e}"))?;
        if let Some(task) = tasks.iter().find(|t| t.id == wanted) {
            return Ok(task.clone());
        }
        let lower = wanted.to_lowercase();
        let named: Vec<&Schedule> = tasks
            .iter()
            .filter(|t| t.label.to_lowercase() == lower)
            .collect();
        let matches = if named.is_empty() {
            described_by(&tasks, wanted)
        } else {
            named
        };
        let names = |from: &[&Schedule]| {
            from.iter()
                .map(|t| format!("\"{}\"", t.label))
                .collect::<Vec<_>>()
                .join(", ")
        };
        match matches.as_slice() {
            [one] => Ok((*one).clone()),
            [] if tasks.is_empty() => Err("There are no schedules yet.".to_string()),
            [] => Err(format!(
                "No schedule fits \"{wanted}\". Send one of these names exactly: {}.",
                names(&tasks.iter().collect::<Vec<_>>())
            )),
            many => Err(format!(
                "\"{wanted}\" fits more than one schedule: {}. Ask which they mean.",
                names(many)
            )),
        }
    }
}

/// Words that say nothing about which schedule is meant.
const SCHEDULE_FILLER: &[&str] = &[
    "the",
    "and",
    "for",
    "that",
    "this",
    "one",
    "schedule",
    "schedules",
    "scheduled",
    "task",
    "tasks",
    "job",
    "every",
    "each",
    "daily",
];

fn telling_words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3 && !SCHEDULE_FILLER.contains(w))
        .map(str::to_string)
        .collect()
}

/// The part of the day a repeat falls in, as someone would refer to it.
fn day_part(cron: &str) -> &'static str {
    use pond_core::shared::domain::when_repeats::{repeat_from_cron, Repeat};
    let hour = match repeat_from_cron(cron) {
        Some(Repeat::Daily { at } | Repeat::Weekly { at, .. } | Repeat::Monthly { at, .. }) => {
            chrono::Timelike::hour(&at)
        }
        _ => return "",
    };
    match hour {
        5..=11 => "morning",
        12..=16 => "afternoon",
        17..=20 => "evening",
        _ => "night",
    }
}

/// The schedules `said` describes: those holding every telling word, else the one holding the
/// most when it holds at least two.
fn described_by<'a>(tasks: &'a [Schedule], said: &str) -> Vec<&'a Schedule> {
    let words = telling_words(said);
    if words.is_empty() {
        return Vec::new();
    }
    let scored: Vec<(&Schedule, usize)> = tasks
        .iter()
        .map(|task| {
            let does = match &task.kind {
                TaskKind::AgentPrompt { prompt } => prompt.clone(),
                TaskKind::Webhook { webhook_url } => webhook_url.clone(),
                TaskKind::SensorTrigger(spec) => sensor_rule_summary(spec),
                TaskKind::Routine { actions } => routine_summary(actions),
                TaskKind::MemberReminder { .. } => String::new(),
            };
            let about = format!(
                "{} {does} {} {}",
                shown_label(task),
                when_in_words(&task.cron),
                day_part(&task.cron)
            )
            .to_lowercase();
            let hits = words.iter().filter(|w| about.contains(w.as_str())).count();
            (task, hits)
        })
        .collect();
    let all: Vec<&Schedule> = scored
        .iter()
        .filter(|(_, hits)| *hits == words.len())
        .map(|(task, _)| *task)
        .collect();
    if !all.is_empty() {
        return all;
    }
    let best = scored.iter().map(|(_, hits)| *hits).max().unwrap_or(0);
    if best < 2 {
        return Vec::new();
    }
    scored
        .iter()
        .filter(|(_, hits)| *hits == best)
        .map(|(task, _)| *task)
        .collect()
}

#[tool_router]
impl ScheduleMcpServer {
    /// All tools, without constructing the server; the generated `tool_router()` is private.
    pub(crate) fn tool_defs() -> Vec<rmcp::model::Tool> {
        let mut tools = Self::tool_router().list_all();
        tools.extend(Self::todo_tool_router().list_all());
        tools.extend(Self::plan_tool_router().list_all());
        tools
    }

    pub fn new(
        scheduler: Arc<dyn SchedulerPort>,
        settings_repo: Arc<dyn SettingsRepository + Send + Sync>,
    ) -> Self {
        Self {
            scheduler,
            settings_repo,
            authority: Dep::Installed(crate::speaker_authority),
            turns: None,
            // `todo_tools.rs` and `plan_tools.rs` hold the other routers.
            tool_router: Self::tool_router() + Self::todo_tool_router() + Self::plan_tool_router(),
        }
    }

    #[tool(
        description = "List the schedules: what each one does, when it runs, and whether it is paused."
    )]
    async fn list_schedules(
        &self,
        _ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let tasks = self.scheduler.list_tasks().await.map_err(|e| {
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Error listing schedules: {e}"),
                None,
            )
        })?;
        let text = if tasks.is_empty() {
            "No scheduled tasks.".to_string()
        } else {
            tasks
                .iter()
                .map(|t| {
                    // A sensor rule fires on a reading, not a clock, so a zone would only mislead.
                    let when = match &t.kind {
                        TaskKind::SensorTrigger(_) => when_in_words(&t.cron),
                        _ => format!(
                            "{}, {} time",
                            when_in_words(&t.cron),
                            crate::format::zone_place(&t.timezone)
                        ),
                    };
                    format!(
                        "- \"{}\" | {when} | {} | {}",
                        shown_label(t),
                        kind_words(&t.kind),
                        status_label(t),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        let ui_schedules: Vec<serde_json::Value> = tasks
            .iter()
            .map(|t| {
                let prompt_preview = match &t.kind {
                    TaskKind::AgentPrompt { prompt } => prompt.clone(),
                    TaskKind::Webhook { webhook_url } => webhook_url.clone(),
                    TaskKind::SensorTrigger(spec) => sensor_rule_summary(spec),
                    TaskKind::Routine { actions } => routine_summary(actions),
                    TaskKind::MemberReminder { .. } => PRIVATE_REMINDER.to_string(),
                };
                serde_json::json!({
                    "id": t.id,
                    "name": shown_label(t),
                    "cron": t.cron,
                    "when": when_in_words(&t.cron),
                    "timezone": t.timezone,
                    "kind": kind_label(&t.kind),
                    "status": status_label(t),
                    "prompt": prompt_preview,
                })
            })
            .collect();
        let ui_data = serde_json::json!({ "schedules": ui_schedules });
        Ok(crate::format::with_card(text, "schedule", &ui_data))
    }

    #[tool(description = "\
A countdown from now, in minutes or hours: \"set a timer for 10 minutes\". It fires once. For \
a time of day, a date, or to remind the person of a task, use add_reminder.")]
    async fn set_timer(
        &self,
        ctx: RequestContext<RoleServer>,
        params: Parameters<SetTimerParams>,
    ) -> Result<CallToolResult, ErrorData> {
        crate::set_current_tool("set_timer");
        self.timer_result(&ctx.meta, params.0).await
    }

    /// The body of `set_timer`, apart from the rmcp wrapper so tests can call it.
    pub async fn timer_result(
        &self,
        meta: &RequestMetaObject,
        p: SetTimerParams,
    ) -> Result<CallToolResult, ErrorData> {
        let raw = if p.duration.trim().is_empty() {
            ["in", "delay", "after", "for", "time"]
                .iter()
                .find_map(|k| p.extra.get(*k).and_then(|v| v.as_str()))
                .unwrap_or_default()
                .to_string()
        } else {
            p.duration.clone()
        };

        let Some(delta) = parse_duration(&raw) else {
            // A time of day or a date is a reminder the model sent to the wrong tool; with
            // something to remind them of, it is kept as one rather than asked for again.
            let about = [p.prompt.trim(), p.name.trim()]
                .into_iter()
                .find(|t| !t.is_empty());
            if let (Some(about), false) = (about, raw.trim().is_empty()) {
                let reminder = crate::todo_tools::AddTodoParams {
                    text: about.to_string(),
                    kind: Some("reminder".to_string()),
                    when: Some(raw.trim().to_string()),
                    ..Default::default()
                };
                return Ok(crate::todo_tools::add(meta, reminder).await.into_result());
            }
            return Ok(with_receipt(
                "No timer was set. A timer needs a length of time as `duration`: \"10 \
                 minutes\", \"1h30m\", \"90 seconds\". For a time of day or a date, call \
                 add_reminder with `when` instead.",
                Receipt::not_set(
                    "timer",
                    about.unwrap_or(raw.trim()),
                    "I could not tell how long the timer should run.",
                ),
            ));
        };

        let fire_at = chrono::Utc::now() + delta;
        let timezone = self
            .settings_repo
            .get()
            .await
            .map(|s| s.timezone)
            .unwrap_or_else(|_| "UTC".to_string());

        let label = if p.name.trim().is_empty() {
            format!("Timer: {}", raw.trim())
        } else {
            p.name.trim().to_string()
        };
        let prompt = if p.prompt.trim().is_empty() {
            format!("The timer \"{}\" has finished. Tell the user.", label)
        } else {
            p.prompt.trim().to_string()
        };

        let kind = match self.prompt_kind(meta, prompt, p.private).await {
            Ok(kind) => kind,
            Err(refusal) => return Ok(refusal),
        };

        let id = format!("timer-{}", uuid::Uuid::new_v4());
        let req = pond_core::user_data::ports::scheduler::CreateScheduleRequest {
            ask_if_missed: false,
            id: id.clone(),
            label: label.clone(),
            // Display-only sentinel: a 6-field cron has no year, so it can't express "once".
            cron: pond_core::user_data::domain::schedule::CRON_ONCE.to_string(),
            fire_at: Some(fire_at),
            once: false,
            timezone,
            kind,
        };

        match self.scheduler.create_task(req).await {
            Ok(_) => Ok(with_receipt(
                format!(
                    "Timer set: \"{label}\" [{id}] — fires once at {}.",
                    fire_at.format("%H:%M:%S UTC")
                ),
                Receipt::set("timer", label.clone(), Some(id.clone())),
            )),
            Err(e) => Ok(with_receipt(
                format!("Could not set the timer: {e}."),
                Receipt::not_set("timer", label.clone(), COULD_NOT_SAVE),
            )),
        }
    }

    #[tool(description = "\
Have Goose do work by itself again and again: \"every weekday at 7am give me the weather and \
my day\". `when` is how often, in plain words; `prompt` is what to do each time. Only to \
remind the person of something, use add_reminder instead: it repeats too. To change an existing \
schedule, pass its name as `id` with only the fields that change.")]
    async fn create_schedule(
        &self,
        ctx: RequestContext<RoleServer>,
        params: Parameters<ScheduleUpsertParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.upsert_result(&ctx.meta, params.0).await
    }

    /// The body of `create_schedule`, apart from the rmcp wrapper so tests can call it.
    pub async fn upsert_result(
        &self,
        meta: &RequestMetaObject,
        p: ScheduleUpsertParams,
    ) -> Result<CallToolResult, ErrorData> {
        let given = |text: &Option<String>| {
            text.as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
        };
        let when = given(&p.when).or_else(|| {
            p.extra
                .get("cron")
                .and_then(|v| v.as_str())
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
        });
        // What was asked for, for the receipt of a schedule that could not be set.
        let asked = given(&p.name)
            .or_else(|| given(&p.prompt))
            .unwrap_or_else(|| p.id.trim().to_string());
        let zone = match given(&p.timezone) {
            Some(place) => match zone_from_place(&place) {
                Some(tz) => Some(tz.name().to_string()),
                None => {
                    return Ok(with_receipt(
                        format!(
                            "Nothing was changed: \"{place}\" is not a place or time zone the \
                             Pond knows. Name a city, or leave `timezone` out for their own time."
                        ),
                        Receipt::not_set(
                            "schedule",
                            asked,
                            format!("\"{place}\" is not a place or time zone I know."),
                        ),
                    ))
                }
            },
            None => None,
        };

        if p.id.trim().is_empty() {
            let timezone = match zone {
                Some(zone) => zone,
                None => self.home_zone().await,
            };
            let today = zone_from_place(&timezone)
                .map(|tz| chrono::Utc::now().with_timezone(&tz).date_naive())
                .unwrap_or_else(|| chrono::Utc::now().date_naive());
            let user_msg = crate::last_user_message();

            // The model's words first; the person's own message only when it sent none that
            // name a repeat.
            let from_model = when.as_deref().map(|w| repeat_said(w, today));
            let repeat = match from_model {
                Some(Ok(found)) => Ok(found),
                Some(Err(unclear)) if unclear != RepeatUnclear::NoCadence => Err(unclear),
                _ => repeat_said(&user_msg, today),
            };
            let (cron, words) = match repeat {
                Ok(found) => found,
                Err(unclear) => {
                    return Ok(with_receipt(
                        format!("Nothing was scheduled. {}", unclear.advice()),
                        Receipt::not_set("schedule", asked, HOW_OFTEN_UNCLEAR),
                    ));
                }
            };

            let prompt = given(&p.prompt).unwrap_or_else(|| {
                extract_prompt_from_message(&user_msg.to_lowercase(), &user_msg)
            });
            if prompt.trim().is_empty() {
                return Ok(with_receipt(
                    "Nothing was scheduled. Send `prompt`: what Goose should do each time.",
                    Receipt::not_set(
                        "schedule",
                        asked,
                        "I could not tell what it should do each time.",
                    ),
                ));
            }
            let label = given(&p.name).unwrap_or_else(|| clipped(&prompt, 40));
            let kind = match self.prompt_kind(meta, prompt.clone(), p.private).await {
                Ok(kind) => kind,
                Err(refusal) => return Ok(refusal),
            };

            let req = CreateScheduleRequest {
                ask_if_missed: false,
                fire_at: None,
                once: false,
                id: uuid::Uuid::new_v4().to_string(),
                label,
                cron,
                timezone,
                kind,
            };
            return match self.scheduler.create_task(req).await {
                Ok(schedule) => Ok(with_receipt(
                    format!(
                        "Scheduled \"{}\": {words}, {} time. Each time Goose is asked: \
                         \"{prompt}\"",
                        schedule.label,
                        crate::format::zone_place(&schedule.timezone),
                    ),
                    Receipt::set(
                        "schedule",
                        format!("{}: {words}", schedule.label),
                        Some(schedule.id.clone()),
                    ),
                )),
                Err(e) => Ok(with_receipt(
                    format!("Nothing was scheduled: {e}"),
                    Receipt::not_set("schedule", asked, COULD_NOT_SAVE),
                )),
            };
        }

        let existing = match self.find(&p.id).await {
            Ok(schedule) => schedule,
            Err(why) => {
                return Ok(with_receipt(
                    format!("Nothing was changed. {why}"),
                    Receipt::not_set("schedule", asked, "I could not find that schedule."),
                ))
            }
        };
        if let Err(refusal) = self.may_change(meta, &existing).await {
            return Ok(refusal);
        }
        let cron = match when.as_deref() {
            Some(w) => {
                let zone_name = zone.clone().unwrap_or_else(|| existing.timezone.clone());
                let today = zone_from_place(&zone_name)
                    .map(|tz| chrono::Utc::now().with_timezone(&tz).date_naive())
                    .unwrap_or_else(|| chrono::Utc::now().date_naive());
                match repeat_said(w, today) {
                    Ok((cron, _)) => Some(cron),
                    Err(unclear) => {
                        return Ok(with_receipt(
                            format!("Nothing was changed. {}", unclear.advice()),
                            Receipt::not_set("schedule", asked, HOW_OFTEN_UNCLEAR),
                        ));
                    }
                }
            }
            None => None,
        };
        let req = UpdateScheduleRequest {
            ask_if_missed: None,
            fire_at: None,
            once: false,
            label: given(&p.name),
            cron,
            timezone: zone,
            // A member's reminder stays theirs when its words change.
            kind: given(&p.prompt).map(|prompt| existing.kind.with_prompt(prompt)),
        };
        match self.scheduler.update_task(&existing.id, req).await {
            Ok(schedule) => {
                let does = match &schedule.kind {
                    TaskKind::AgentPrompt { prompt } => clipped(prompt, 60),
                    TaskKind::Webhook { webhook_url } => format!("webhook: {webhook_url}"),
                    TaskKind::SensorTrigger(spec) => sensor_rule_summary(spec),
                    TaskKind::Routine { actions } => routine_summary(actions),
                    TaskKind::MemberReminder { .. } => PRIVATE_REMINDER.to_string(),
                };
                Ok(with_receipt(
                    format!(
                        "Changed \"{}\": {}, {} time ({does})",
                        schedule.label,
                        when_in_words(&schedule.cron),
                        crate::format::zone_place(&schedule.timezone),
                    ),
                    Receipt::set(
                        "schedule",
                        format!("{}: {}", schedule.label, when_in_words(&schedule.cron)),
                        Some(schedule.id.clone()),
                    ),
                ))
            }
            Err(e) => Ok(with_receipt(
                format!(
                    "Nothing was changed: \"{}\" could not be updated: {e}",
                    existing.label
                ),
                Receipt::not_set("schedule", existing.label.clone(), COULD_NOT_SAVE),
            )),
        }
    }

    // One tool with an action verb: fewer near-identical tools for the model to tell apart.
    #[tool(
        description = "Delete, pause, resume or run now an existing schedule, named by its name or id."
    )]
    async fn schedule_action(
        &self,
        ctx: RequestContext<RoleServer>,
        params: Parameters<ScheduleActionParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.action_result(&ctx.meta, params.0).await
    }

    async fn action_result(
        &self,
        meta: &RequestMetaObject,
        params: ScheduleActionParams,
    ) -> Result<CallToolResult, ErrorData> {
        let action = params.action.trim().to_ascii_lowercase().replace(' ', "_");
        let past = match action.as_str() {
            "delete" | "remove" | "cancel" => "deleted",
            "pause" | "stop" => "paused",
            "resume" | "unpause" | "start" => "resumed",
            "run_now" | "run" => "started now",
            other => {
                return Err(ErrorData::new(
                    ErrorCode::INVALID_PARAMS,
                    format!("unknown action '{other}' -- use delete, pause, resume or run_now"),
                    None,
                ))
            }
        };
        if past == "started now"
            && crate::session_meta::from_a_scheduled_run(meta, self.turns.clone())
        {
            return said(A_RUN_STARTS_NO_SCHEDULE);
        }
        let schedule = match self.find(&params.id).await {
            Ok(schedule) => schedule,
            Err(why) => return said(format!("Nothing was {past}. {why}")),
        };
        if let Err(refusal) = self.may_change(meta, &schedule).await {
            return Ok(refusal);
        }
        let id = schedule.id.as_str();
        let result = match past {
            "deleted" => self.scheduler.delete_task(id).await,
            "paused" => self.scheduler.pause_task(id).await,
            "resumed" => self.scheduler.resume_task(id).await,
            _ => self.scheduler.run_now(id).await,
        };
        match result {
            Ok(()) => said(format!("\"{}\" was {past}.", shown_label(&schedule))),
            Err(e) => Err(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                format!("Failed to {action} schedule: {e}"),
                None,
            )),
        }
    }

    #[tool(
        description = "The time now in other places: cities, countries or time zones. Default: the person's own."
    )]
    async fn world_clock(
        &self,
        _ctx: RequestContext<RoleServer>,
        params: Parameters<WorldClockParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut places: Vec<String> = match params.0.places {
            Some(serde_json::Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::to_string)
                .collect(),
            Some(serde_json::Value::String(text)) => text
                .split([',', ';'])
                .flat_map(|part| part.split(" and "))
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        };
        places.retain(|p| !p.trim().is_empty());
        if places.is_empty() {
            places.push(self.home_zone().await);
        }

        let now = chrono::Utc::now();
        let lines: Vec<String> = places
            .iter()
            .map(|place| {
                let place = place.trim();
                match zone_from_place(place) {
                    Some(tz) => {
                        let local = now.with_timezone(&tz);
                        let offset = pond_core::user_data::services::location::format_offset(
                            chrono::Offset::fix(local.offset()),
                            pond_core::user_data::services::location::OffsetStyle::Prose,
                        );
                        format!(
                            "- {place}: {} ({}, {offset})",
                            local.format("%A, %d %B %Y %I:%M %p"),
                            local.format("%Z"),
                        )
                    }
                    None => format!(
                        "- {place}: not a place the Pond has a time zone for. Name the \
                         nearest large city."
                    ),
                }
            })
            .collect();
        said(lines.join("\n"))
    }
}

// `router = self.tool_router` is load-bearing: the default is this impl block's router alone,
// which drops the composed to-do tools from `list_tools`, so the model is never offered them.
#[tool_handler(router = self.tool_router)]
impl ServerHandler for ScheduleMcpServer {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_protocol_version(ProtocolVersion::V_2024_11_05)
            .with_server_info(Implementation::new(
                "giap-schedule",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "GIAP Schedule MCP server — the person's to-dos and reminders, one-shot timers, repeating schedules, and event rules.\n\n\
                 Tools: add_reminder, list_todos, complete_todo (the person's own reminders and to-dos, \
                 at a time, a repeat or a place), set_timer (a countdown, e.g. '10m', '1h30m'), \
                 create_schedule (something Goose does again and again; `when` in plain words, \
                 e.g. 'every weekday at 7am'; also changes one), \
                 list_schedules, schedule_action (delete | pause | resume | run_now), world_clock.",
            )
    }
}

// ── Message helpers ────────────────────────────────────────────────────────

/// The task part of a scheduling message, with scheduling and time words stripped.
pub fn extract_prompt_from_message(lower: &str, original: &str) -> String {
    let strip_patterns = [
        "schedule to ",
        "schedule ",
        "set up a ",
        "set up ",
        "every morning ",
        "every day ",
        "every evening ",
        "every night ",
        "every hour ",
        "every week ",
        "every minute ",
        "daily ",
        "hourly ",
        "weekly ",
        "remind me to ",
        "remind me ",
        "at ",
        "by ",
    ];

    let mut work = lower.to_string();

    for pat in &strip_patterns {
        if let Some(rest) = work.strip_prefix(pat) {
            work = rest.to_string();
        }
    }

    let time_re_patterns = [
        "at ",
        "every morning",
        "every day",
        "every evening",
        "every night",
        "every hour",
        "every week",
        "every minute",
        "daily",
        "hourly",
        "weekly",
    ];
    for pat in &time_re_patterns {
        work = work.replace(pat, " ");
    }

    let cleaned: String = work
        .split_whitespace()
        .filter(|w| {
            !w.chars().all(|c| c.is_ascii_digit() || c == ':')
                && *w != "am"
                && *w != "pm"
                && *w != "a.m."
                && *w != "p.m."
        })
        .collect::<Vec<_>>()
        .join(" ");

    let trimmed = cleaned.trim().to_string();

    if trimmed.len() < 5 {
        return original.trim().to_string();
    }

    let mut chars = trimmed.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_uppercase(), chars.collect::<String>()),
        None => original.trim().to_string(),
    }
}

/// Upcoming tasks as a system-prompt block (`## Upcoming Scheduled Tasks`), or `None` if none.
pub async fn try_upcoming_schedules_context(scheduler: &dyn SchedulerPort) -> Option<String> {
    let tasks = scheduler.list_upcoming(5).await.ok()?;
    if tasks.is_empty() {
        return None;
    }
    let lines: Vec<String> = tasks
        .iter()
        .map(|t| {
            let kind_label = match &t.kind {
                TaskKind::AgentPrompt { prompt } => {
                    format!("agent: \"{}\"", clipped(prompt, 60))
                }
                TaskKind::Webhook { webhook_url } => {
                    format!("webhook: {webhook_url}")
                }
                TaskKind::SensorTrigger(spec) => {
                    format!("rule: {}", sensor_rule_summary(spec))
                }
                TaskKind::Routine { actions } => format!("routine: {}", routine_summary(actions)),
                TaskKind::MemberReminder { .. } => PRIVATE_REMINDER.to_string(),
            };
            format!(
                "- \"{}\" — {}, {} time ({})",
                shown_label(t),
                when_in_words(&t.cron),
                t.timezone,
                kind_label
            )
        })
        .collect();
    Some(format!("## Upcoming Scheduled Tasks\n{}", lines.join("\n")))
}

/// One-line human summary of a sensor rule, shared by every display site.
pub(crate) fn sensor_rule_summary(spec: &SensorTriggerSpec) -> String {
    let src = match spec.source.kind {
        TriggerSourceKind::Sensor => "sensor",
        TriggerSourceKind::Camera => "camera",
        TriggerSourceKind::Device => "device",
    };
    format!(
        "on {src} {}/{} → {} action(s)",
        spec.source.device_id.as_deref().unwrap_or("any"),
        spec.source.signal.as_deref().unwrap_or("any"),
        spec.actions.len(),
    )
}

// ── Static deps + spawn function for Goose builtin registry ──────────────

use std::sync::OnceLock;
use tokio::io::DuplexStream;

struct ScheduleDeps {
    scheduler: Arc<dyn SchedulerPort>,
    settings_repo: Arc<dyn SettingsRepository + Send + Sync>,
}

static SCHEDULE_DEPS: OnceLock<ScheduleDeps> = OnceLock::new();

/// Initialize schedule server dependencies. Call once at startup.
pub fn init_schedule_deps(
    scheduler: Arc<dyn SchedulerPort>,
    settings_repo: Arc<dyn SettingsRepository + Send + Sync>,
) {
    let _ = SCHEDULE_DEPS.set(ScheduleDeps {
        scheduler,
        settings_repo,
    });
}

pub(crate) fn scheduler_and_settings() -> Option<(
    Arc<dyn SchedulerPort>,
    Arc<dyn SettingsRepository + Send + Sync>,
)> {
    SCHEDULE_DEPS
        .get()
        .map(|d| (d.scheduler.clone(), d.settings_repo.clone()))
}

pub async fn upcoming_schedules_context() -> Option<String> {
    let (scheduler, _) = scheduler_and_settings()?;
    try_upcoming_schedules_context(scheduler.as_ref()).await
}

/// Spawn function compatible with Goose's `SpawnServerFn` type.
pub fn spawn_schedule_server(reader: DuplexStream, writer: DuplexStream) {
    // No deps = this binary didn't install this family: skip, as a panic kills every builtin.
    let Some(deps) = SCHEDULE_DEPS.get() else {
        tracing::error!(
            "spawn_schedule_server called before init_schedule_deps — extension will not start"
        );
        return;
    };
    let server = ScheduleMcpServer::new(deps.scheduler.clone(), deps.settings_repo.clone());
    crate::serve_builtin("giap-schedule", server, reader, writer);
}

// ── Tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_prompt_strips_prefixes() {
        let lower = "schedule to get weather at 10 am every morning";
        let original = "Schedule to get weather at 10 am every morning";
        let prompt = extract_prompt_from_message(lower, original);
        assert!(!prompt.to_lowercase().contains("schedule to"));
    }

    #[test]
    fn a_repeat_is_taken_from_words_or_from_a_cron_an_older_caller_sends() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 11, 12).unwrap();
        assert_eq!(
            repeat_said("every weekday at 7am", today),
            Ok((
                "0 0 7 * * 1-5".to_string(),
                "every weekday at 07:00".to_string()
            ))
        );
        assert_eq!(
            repeat_said("0 30 8 * * *", today),
            Ok(("0 30 8 * * *".to_string(), "every day at 08:30".to_string()))
        );
        assert_eq!(
            repeat_said("30 8 * * *", today),
            Ok(("0 30 8 * * *".to_string(), "every day at 08:30".to_string()))
        );
        assert_eq!(repeat_said("at 3 pm", today), Err(RepeatUnclear::NoCadence));
    }

    fn schedule(label: &str, cron: &str, prompt: &str) -> Schedule {
        Schedule {
            id: label.to_string(),
            label: label.to_string(),
            cron: cron.to_string(),
            fire_at: None,
            timezone: "Africa/Nairobi".to_string(),
            kind: TaskKind::AgentPrompt {
                prompt: prompt.to_string(),
            },
            paused: false,
            currently_running: false,
            last_run: None,
            next_run: None,
            created_at: chrono::Utc::now(),
            ask_if_missed: false,
            missed_run: None,
        }
    }

    #[test]
    fn a_schedule_is_found_by_words_that_describe_only_it() {
        let tasks = vec![
            schedule(
                "give me the weather and what is on my...",
                "0 0 7 * * 1-5",
                "give me the weather and what is on my day",
            ),
            schedule("Daily Briefing", "0 0 6 * * *", "brief me on the news"),
            schedule(
                "movies",
                "0 0 18 * * 5",
                "what films are showing this weekend",
            ),
        ];
        let found = |said: &str| -> Vec<&str> {
            described_by(&tasks, said)
                .iter()
                .map(|t| t.label.as_str())
                .collect()
        };
        assert_eq!(
            found("weekday morning weather"),
            vec!["give me the weather and what is on my..."]
        );
        assert_eq!(found("the briefing schedule"), vec!["Daily Briefing"]);
        assert_eq!(found("Friday evening films"), vec!["movies"]);
        assert_eq!(
            found("morning").len(),
            2,
            "two run in the morning, so it is asked"
        );
        assert!(found("gardening").is_empty());
        assert!(found("the schedule").is_empty());
    }

    #[test]
    fn a_schedule_s_time_is_shown_in_words() {
        assert_eq!(
            when_in_words("0 0 8 * * 1,4"),
            "every Monday and Thursday at 08:00"
        );
        assert_eq!(when_in_words(CRON_ONCE), "once");
        assert_eq!(when_in_words("@event"), "when its rule matches");
    }

    #[test]
    fn a_long_prompt_is_clipped_on_a_character_boundary() {
        assert_eq!(clipped("habari", 40), "habari");
        let long = "é".repeat(50);
        assert_eq!(clipped(&long, 40).chars().count(), 40);
    }

    // ── One-shot timers ───────────────────────────────────────────────────

    /// A 6-field cron has no year field, so a timer written as cron is an annual alarm.
    #[test]
    fn a_timer_is_not_expressible_as_cron() {
        use pond_core::user_data::domain::schedule::CRON_ONCE;
        // Deliberately unparseable, so nothing is tempted to evaluate it.
        assert!(CRON_ONCE.starts_with('@'));
        assert_eq!(CRON_ONCE.split_whitespace().count(), 1);
        // Distinct from the event sentinel, so a list can tell a timer from a sensor rule.
        assert_ne!(CRON_ONCE, "@event");
    }

    #[test]
    fn durations_parse_in_the_forms_people_say_them() {
        let cases = [
            ("10 minutes", 600),
            ("10 min", 600),
            ("10m", 600),
            ("1 hour", 3600),
            ("2h", 7200),
            ("90 seconds", 90),
            ("90s", 90),
            ("1h30m", 5400),
            ("1 h 30 m", 5400),
        ];
        for (text, secs) in cases {
            assert_eq!(
                parse_duration(text).map(|d| d.num_seconds()),
                Some(secs),
                "failed on {text:?}"
            );
        }
    }

    #[test]
    fn an_unreadable_duration_is_refused_rather_than_guessed() {
        for text in ["", "   ", "soon", "later", "tomorrow", "0 minutes", "-5m"] {
            assert_eq!(parse_duration(text), None, "guessed at {text:?}");
        }
    }

    #[test]
    fn month_is_not_silently_read_as_minutes() {
        assert_eq!(parse_duration("3 months"), None);
        assert_eq!(parse_duration("3 mo"), None);
        assert_eq!(parse_duration("3 min").map(|d| d.num_seconds()), Some(180));
    }
}

#[cfg(test)]
mod private_reminder_tests {
    //! A reminder said to be "just for me" belongs to the speaker, and stays theirs when edited.

    use super::*;
    use crate::session_meta::fakes::{meta, FixedSpeaker};
    use pond_core::user_data::domain::profile::ProfileScope;
    use pond_core::user_data::domain::schedule::{Schedule, ScheduleRun};
    use pond_core::user_data::mocks::mock_settings::MockSettingsRepository;
    use pond_core::user_data::ports::schedule_execution::ScheduleExecutor;
    use std::sync::Mutex;

    /// Stores what it is given, and the ids asked to run now; nothing fires.
    #[derive(Default)]
    struct Stored(Mutex<Vec<Schedule>>, Mutex<Vec<String>>);

    #[async_trait::async_trait]
    impl SchedulerPort for Stored {
        async fn create_task(&self, req: CreateScheduleRequest) -> anyhow::Result<Schedule> {
            let schedule = Schedule {
                id: req.id,
                label: req.label,
                cron: req.cron,
                fire_at: req.fire_at,
                timezone: req.timezone,
                kind: req.kind,
                paused: false,
                currently_running: false,
                last_run: None,
                next_run: None,
                created_at: chrono::Utc::now(),
                ask_if_missed: req.ask_if_missed,
                missed_run: None,
            };
            self.0.lock().unwrap().push(schedule.clone());
            Ok(schedule)
        }
        async fn list_tasks(&self) -> anyhow::Result<Vec<Schedule>> {
            Ok(self.0.lock().unwrap().clone())
        }
        async fn delete_task(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("not used")
        }
        async fn pause_task(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("not used")
        }
        async fn resume_task(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("not used")
        }
        async fn run_now(&self, id: &str) -> anyhow::Result<()> {
            self.1.lock().unwrap().push(id.to_string());
            Ok(())
        }
        async fn update_task(
            &self,
            id: &str,
            req: UpdateScheduleRequest,
        ) -> anyhow::Result<Schedule> {
            let mut tasks = self.0.lock().unwrap();
            let task = tasks
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(|| anyhow::anyhow!("no task {id}"))?;
            if let Some(kind) = req.kind {
                task.kind = kind;
            }
            Ok(task.clone())
        }
        async fn get_runs(&self, _: &str, _: u32) -> anyhow::Result<Vec<ScheduleRun>> {
            Ok(vec![])
        }
        async fn list_upcoming(&self, _: u32) -> anyhow::Result<Vec<Schedule>> {
            Ok(self.0.lock().unwrap().clone())
        }
        async fn set_executor(&self, _: Arc<dyn ScheduleExecutor>) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn server(speaker: Option<ProfileScope>) -> (ScheduleMcpServer, Arc<Stored>) {
        let stored = Arc::new(Stored::default());
        let server =
            ScheduleMcpServer::new(stored.clone(), Arc::new(MockSettingsRepository::new()))
                .with_speaker_authority(Some(Arc::new(FixedSpeaker {
                    scope: speaker,
                    sole: None,
                })));
        (server, stored)
    }

    fn timer(private: bool) -> SetTimerParams {
        SetTimerParams {
            duration: "10 minutes".into(),
            prompt: "Take the evening tablets".into(),
            private,
            ..Default::default()
        }
    }

    fn text(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect()
    }

    #[tokio::test]
    async fn a_private_timer_belongs_to_the_speaker() {
        let (server, stored) = server(Some(ProfileScope::Owner("grace".into())));
        server.timer_result(&meta(), timer(true)).await.unwrap();
        assert_eq!(
            stored.0.lock().unwrap()[0].kind,
            TaskKind::MemberReminder {
                profile_id: "grace".into(),
                prompt: "Take the evening tablets".into()
            }
        );
    }

    #[tokio::test]
    async fn a_timer_for_the_household_stays_a_household_prompt() {
        let (server, stored) = server(Some(ProfileScope::Owner("grace".into())));
        server.timer_result(&meta(), timer(false)).await.unwrap();
        assert!(matches!(
            stored.0.lock().unwrap()[0].kind,
            TaskKind::AgentPrompt { .. }
        ));
    }

    #[tokio::test]
    async fn a_private_reminder_from_an_unknown_speaker_is_not_set() {
        let (server, stored) = server(Some(ProfileScope::Guest));
        let reply = server.timer_result(&meta(), timer(true)).await.unwrap();
        assert!(stored.0.lock().unwrap().is_empty());
        assert!(text(&reply).contains("Nothing was set"), "{}", text(&reply));
    }

    #[tokio::test]
    async fn editing_a_members_reminder_keeps_it_theirs_and_listings_hide_it() {
        let (server, stored) = server(Some(ProfileScope::Owner("grace".into())));
        let created = server
            .upsert_result(
                &meta(),
                ScheduleUpsertParams {
                    when: Some("every day at 8pm".into()),
                    prompt: Some("Take the evening tablets".into()),
                    name: Some("Evening".into()),
                    private: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let id = stored.0.lock().unwrap()[0].id.clone();
        assert!(text(&created).contains("Scheduled"), "{}", text(&created));

        let updated = server
            .upsert_result(
                &meta(),
                ScheduleUpsertParams {
                    id: id.clone(),
                    prompt: Some("Take the blue tablets".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            stored.0.lock().unwrap()[0].kind,
            TaskKind::MemberReminder {
                profile_id: "grace".into(),
                prompt: "Take the blue tablets".into()
            }
        );
        assert!(!text(&updated).contains("blue"), "{}", text(&updated));

        let upcoming = try_upcoming_schedules_context(stored.as_ref())
            .await
            .unwrap();
        assert!(upcoming.contains(PRIVATE_REMINDER), "{upcoming}");
        assert!(!upcoming.contains("tablets"), "{upcoming}");
    }

    #[tokio::test]
    async fn only_the_member_a_reminder_belongs_to_may_change_it() {
        let (grace, stored) = server(Some(ProfileScope::Owner("grace".into())));
        grace.timer_result(&meta(), timer(true)).await.unwrap();
        let id = stored.0.lock().unwrap()[0].id.clone();
        let other = ScheduleMcpServer::new(stored.clone(), Arc::new(MockSettingsRepository::new()))
            .with_speaker_authority(Some(Arc::new(FixedSpeaker {
                scope: Some(ProfileScope::Owner("emmanuel".into())),
                sole: None,
            })));
        let reply = other
            .upsert_result(
                &meta(),
                ScheduleUpsertParams {
                    id,
                    prompt: Some("Skip the tablets".into()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(text(&reply).contains("only they can"), "{}", text(&reply));
        assert_eq!(
            stored.0.lock().unwrap()[0].kind,
            TaskKind::MemberReminder {
                profile_id: "grace".into(),
                prompt: "Take the evening tablets".into()
            }
        );
    }

    /// The household's timer, and the server seeing `meta()`'s turn as one in `pond_session`.
    async fn run_from(pond_session: &str, scope: ProfileScope) -> (CallToolResult, Arc<Stored>) {
        use pond_core::shared::domain::orchestration::DelegationAuthority;
        let (server, stored) = server(Some(ProfileScope::Owner("grace".into())));
        server.timer_result(&meta(), timer(false)).await.unwrap();
        let id = stored.0.lock().unwrap()[0].id.clone();
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let _lease = turns.publish(
            "engine-1",
            DelegationAuthority::for_turn(pond_session, scope, ["giap-schedule__schedule_action"]),
            Default::default(),
        );
        let server = ScheduleMcpServer {
            turns: Some(turns.clone()),
            ..server
        };
        let reply = server
            .action_result(
                &meta(),
                ScheduleActionParams {
                    id,
                    action: "run_now".into(),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        (reply, stored)
    }

    #[tokio::test]
    async fn a_schedules_run_cannot_start_a_schedule_and_so_itself_again() {
        let (reply, stored) = run_from("sched-standup-1797832363", ProfileScope::Guest).await;
        assert!(
            text(&reply).contains("Nothing was started"),
            "{}",
            text(&reply)
        );
        assert!(stored.1.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_person_still_runs_a_schedule_now() {
        let (reply, stored) = run_from("chat-1", ProfileScope::Owner("grace".into())).await;
        assert!(text(&reply).contains("started now"), "{}", text(&reply));
        assert_eq!(stored.1.lock().unwrap().len(), 1);
    }
}
