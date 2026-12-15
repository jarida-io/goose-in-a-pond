//! Device Control MCP server: describe, read and set devices via [`DeviceControlPort`]. The
//! desktop Hub drives devices through these same tools (`POST /api/v1/tools/invoke`).

use chrono::Utc;
use pond_core::shared::services::child_sessions::{process_child_sessions, ChildSessionRegistry};
use pond_core::shared::services::turn_authority::TurnAuthorityRegistry;
use pond_core::user_data::domain::profile::{ProfileScope, Role};
use pond_core::user_data::ports::device_control::{
    DeviceControlPort, DeviceDescription, DeviceState, DeviceStatePatch, ModeChange, ValueSpec,
};
use pond_core::user_data::ports::device_registry::{device_type_label, Device, DeviceRegistry};
use pond_core::user_data::ports::guest_device_access::GuestDeviceAccess;
use pond_core::user_data::ports::guest_room_access::GuestRoomAccess;
use pond_core::user_data::ports::last_action::{LastActionRepository, LastDeviceAction};
use pond_core::user_data::ports::profile::ProfileRepository;
use pond_core::user_data::services::household_permission::{
    may_control_device, PermissionDecision,
};
use pond_core::user_data::services::unlock_go_ahead::{UnlockCaller, UnlockDecision, UnlockHolds};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{
        CallToolResult, ContentBlock, ErrorData, Implementation, InitializeResult, ProtocolVersion,
        RequestMetaObject, ServerCapabilities, ServerConfig,
    },
    service::RequestContext,
    tool, tool_handler, tool_router, RoleServer, ServerHandler,
};
use schemars::JsonSchema;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

// ── Parameter struct ─────────────────────────────────────────────────────────
// All optional with a flatten absorber, so `{}` or stray fields from a small model still parse.

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DescribeDeviceParams {
    /// Device id, name, or a natural reference like "the fan".
    pub device_id: String,
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: HashMap<String, serde_json::Value>,
}

/// No fields of its own: undo acts on whoever is asking, not on anything they name.
#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct UndoLastActionParams {
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct SetDeviceStateParams {
    /// Device id or name.
    #[serde(default)]
    pub device_id: String,
    /// On (true) or off (false).
    #[serde(default)]
    pub power: Option<bool>,
    /// 0-100 percent.
    #[serde(default)]
    pub brightness: Option<u8>,
    /// Degrees Celsius.
    #[serde(default)]
    pub target_temp: Option<f32>,
    /// Locked (true) or unlocked (false).
    #[serde(default)]
    pub locked: Option<bool>,
    /// Hue degrees 0-360.
    #[serde(default)]
    pub hue: Option<u16>,
    /// 0-100 percent.
    #[serde(default)]
    pub saturation: Option<u8>,
    /// Speaker volume 0-100. A television's level is its VOLUME, not its brightness.
    #[serde(default)]
    pub volume: Option<u8>,
    /// Colour temperature in kelvin — roughly 2000 (warm/amber) to 6500 (cool/daylight).
    /// A device's own achievable range comes from describe_device; this is not the same
    /// control as hue + saturation, and a white cannot be asked for as a hue.
    #[serde(default)]
    pub color_temp: Option<u32>,
    /// 0-100 percent.
    #[serde(default)]
    pub fan_speed: Option<u8>,
    /// Fan mode: off, low, medium, high, on, auto, smart. Prefer over fan_speed
    /// when a mode is named — auto and smart have no percentage.
    #[serde(default)]
    pub fan_mode: Option<String>,
    /// A named appliance setting (wash cycle, spin speed). Name and value come
    /// from describe_device verbatim — never translate or abbreviate them.
    #[serde(default)]
    pub setting: Option<String>,
    /// The value for `setting`. Ignored unless `setting` is given.
    #[serde(default)]
    pub setting_value: Option<String>,
    /// start, stop, pause or resume, for a device that runs cycles.
    #[serde(default)]
    pub operation: Option<String>,
    /// 0-100 percent open (100=fully open).
    #[serde(default)]
    pub position: Option<u8>,
    /// Slat angle, 0-100 percent open. Distinct from position: a blind can be
    /// fully down with slats open. Slatted blinds only.
    #[serde(default)]
    pub tilt: Option<u8>,
    /// Open (true) or shut (false) a valve. Not `power`: a valve has no on/off
    /// switch. Use `position` for how far open, where the valve has a level.
    #[serde(default)]
    pub valve: Option<bool>,
    #[serde(flatten)]
    pub extra: HashMap<String, serde_json::Value>,
}

// ── MCP server ─────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct DeviceControlMcpServer {
    control: Arc<dyn DeviceControlPort + Send + Sync>,
    /// Resolves natural references ("the light", a friendly name) to backend device ids.
    registry: Arc<dyn DeviceRegistry + Send + Sync>,
    /// Rooms an anonymous, unidentified guest voice (`ProfileScope::Guest`) may use devices in.
    guest_room_access: Arc<dyn GuestRoomAccess + Send + Sync>,
    /// Devices an invited, identified guest profile (`Role::Guest`) may use.
    guest_device_access: Arc<dyn GuestDeviceAccess + Send + Sync>,
    /// Only consulted for `Role::Guest`, to read that profile's `guest_until` expiry.
    profile_repo: Arc<dyn ProfileRepository + Send + Sync>,
    /// What "undo" would reverse, kept one per member; `None` where no change can be recorded.
    last_action: Option<Arc<dyn LastActionRepository + Send + Sync>>,
    /// Live turns by engine session; `None` reads the registry installed with the orchestrator.
    turns: Option<Arc<TurnAuthorityRegistry>>,
    children: Arc<ChildSessionRegistry>,
    #[allow(dead_code)] // accessed by rmcp's generated tool_handler code
    tool_router: ToolRouter<Self>,
}

/// Device-reference resolution, shared by every tool that takes a `device_id`.
impl DeviceControlMcpServer {
    /// `Guest` carries no identity of its own, so access is "is this device's room on the
    /// household's guest-accessible list" — a device with no room is refused by default.
    async fn guest_room_denial(
        &self,
        scope: &ProfileScope,
        devices: &[Device],
        device_id: &str,
    ) -> Option<CallToolResult> {
        if !matches!(scope, ProfileScope::Guest) {
            return None;
        }
        let room_id = devices
            .iter()
            .find(|d| d.id == device_id)
            .and_then(|d| d.room_id.as_deref());
        let allowed = match room_id {
            Some(room_id) => self
                .guest_room_access
                .is_guest_accessible(room_id)
                .await
                .unwrap_or(false),
            None => false,
        };
        if allowed {
            None
        } else {
            Some(guidance(format!(
                "'{device_id}' isn't in a room guests can use here."
            )))
        }
    }

    /// An invited, identified guest (`Role::Guest`) is restricted to its own allow-list and,
    /// if time-limited, to before its `guest_until`; so is a member whose role could not be
    /// read, since a failed lookup must never widen. Owner, Member and Developer are untouched,
    /// and an anonymous unidentified voice is `guest_room_denial`'s (it has no profile).
    async fn guest_device_denial(
        &self,
        scope: &ProfileScope,
        role: Option<Role>,
        device_id: &str,
    ) -> Option<CallToolResult> {
        let ProfileScope::Owner(profile_id) = scope else {
            return None;
        };
        if !matches!(role, Some(Role::Guest) | None) {
            return None;
        }
        let guest_until = self
            .profile_repo
            .get(profile_id)
            .await
            .ok()
            .flatten()
            .and_then(|p| p.guest_until);
        let allowed = self
            .guest_device_access
            .allowed_devices(profile_id)
            .await
            .unwrap_or_default();
        match may_control_device(role, device_id, &allowed, guest_until, chrono::Utc::now()) {
            PermissionDecision::Allowed => None,
            PermissionDecision::Denied { reason, .. } => {
                Some(guidance(self.named_denial(reason).await))
            }
        }
    }

    /// A denial reason, with the household's owner(s) named when there are any to name — so a
    /// spoken refusal says who to ask, not just what's missing.
    async fn named_denial(&self, reason: &str) -> String {
        let owners: Vec<String> = self
            .profile_repo
            .list()
            .await
            .map(|profiles| {
                profiles
                    .into_iter()
                    .filter(|p| p.role == Role::Owner)
                    .map(|p| p.display_name)
                    .collect()
            })
            .unwrap_or_default();
        match owners.as_slice() {
            [] => reason.to_string(),
            [name] => format!("{reason} Ask {name}."),
            names => format!("{reason} Ask {}.", names.join(" or ")),
        }
    }

    /// The calling member, if the live turn behind this call resolves to one. `None` for an
    /// unidentified speaker or a household-wide context -- their commands are still carried out,
    /// just never remembered for "undo" (there is nobody specific to remember them for).
    fn owner_for(&self, meta: &RequestMetaObject) -> Option<String> {
        match crate::session_meta::turn_scope(meta, self.turns.clone(), &self.children)? {
            ProfileScope::Owner(id) => Some(id),
            ProfileScope::Household | ProfileScope::Guest => None,
        }
    }

    /// Whose call this is and their household role: carried by a direct dispatch, else read from
    /// the turn behind the call. `Household` (one member, or a household-wide turn) is trusted
    /// as the owner; `Guest` has no profile and so no role.
    async fn caller(&self, ctx: &RequestContext<RoleServer>) -> (ProfileScope, Option<Role>) {
        let scope = crate::session_meta::caller_scope(
            ctx,
            self.turns.clone(),
            &self.children,
            self.profile_repo.as_ref(),
        )
        .await;
        // A schedule runs with nobody present, so its turn reads as a guest's; the household set
        // it up, and a schedule that switches a light must still switch it.
        if matches!(scope, ProfileScope::Guest)
            && crate::session_meta::turn_session(&ctx.meta, self.turns.clone())
                .is_some_and(|session| session.starts_with(SCHEDULE_SESSION_PREFIX))
        {
            return (ProfileScope::Household, Some(Role::Owner));
        }
        let role = match ctx.extensions.get::<Role>() {
            Some(role) => Some(*role),
            None => match &scope {
                ProfileScope::Owner(id) => self
                    .profile_repo
                    .get(id)
                    .await
                    .ok()
                    .flatten()
                    .map(|p| p.role),
                ProfileScope::Household => Some(Role::Owner),
                ProfileScope::Guest => None,
            },
        };
        (scope, role)
    }

    /// Who is asking, for the unlock rule: a live conversation turn, or nobody present. A direct
    /// dispatch carries no turn (any paired client or MCP App iframe can reach it), and neither
    /// does a schedule, so neither can unlock.
    fn unlock_caller(&self, ctx: &RequestContext<RoleServer>) -> UnlockCaller {
        if ctx.extensions.get::<ProfileScope>().is_some() {
            return UnlockCaller::Unattended;
        }
        let Some(engine) = crate::session_meta::session_from_meta(&ctx.meta) else {
            return UnlockCaller::Unattended;
        };
        let Some(turns) = self
            .turns
            .clone()
            .or_else(|| crate::installed_orchestrator_deps().map(|deps| deps.authorities()))
        else {
            return UnlockCaller::Unattended;
        };
        match (
            turns.authority_for_engine_session(&engine),
            turns.turn_serial(&engine),
        ) {
            (Some(authority), Some(turn))
                if !authority.session_id().starts_with(SCHEDULE_SESSION_PREFIX) =>
            {
                UnlockCaller::Turn {
                    session: authority.session_id().to_string(),
                    turn,
                }
            }
            _ => UnlockCaller::Unattended,
        }
    }

    /// The registered id for a caller's reference, or the guidance to send instead.
    async fn resolve_or_explain(
        &self,
        reference: &str,
        tool: &str,
        scope: &ProfileScope,
        role: Option<Role>,
    ) -> Result<String, CallToolResult> {
        match self.registry.list_devices().await {
            Ok(devices) => match resolve_device(reference, &devices) {
                DeviceResolution::Resolved(id) => {
                    if let Some(denial) = self.guest_room_denial(scope, &devices, &id).await {
                        return Err(denial);
                    }
                    if let Some(denial) = self.guest_device_denial(scope, role, &id).await {
                        return Err(denial);
                    }
                    Ok(id)
                }
                DeviceResolution::Ambiguous(names) => Err(guidance(format!(
                    "'{reference}' matches several devices: {}. Which one?",
                    names.join(", ")
                ))),
                DeviceResolution::NotFound => {
                    let known: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
                    Err(guidance(if known.is_empty() {
                        "No devices are registered yet.".to_string()
                    } else {
                        format!(
                            "No device matches '{reference}'. Registered devices: {}.",
                            known.join(", ")
                        )
                    }))
                }
            },
            // Registry down: pass the reference through; a backend may still understand it.
            Err(e) => {
                tracing::warn!(error = %e, tool, "device list unavailable");
                if held_to_guest_devices(scope, role) {
                    return Err(guidance(DEVICES_UNCHECKED.to_string()));
                }
                Ok(reference.to_string())
            }
        }
    }
}

/// The pond session prefix of a schedule's run (`schedule_executors.rs`).
const SCHEDULE_SESSION_PREFIX: &str = "sched-";

/// Why an unlock of `device_id` does not go ahead now, or `None` when it may.
fn unlock_held(caller: &UnlockCaller, device_id: &str) -> Option<String> {
    let decision = UNLOCK_HOLDS.decide(caller, device_id, Instant::now());
    let kind = match decision {
        UnlockDecision::Go => "unlock_go_ahead",
        UnlockDecision::AskFirst => "unlock_held",
        UnlockDecision::WaitForAnswer => "unlock_waiting",
        UnlockDecision::Refused => "unlock_refused",
    };
    tracing::info!(target: "giap::trace", kind, device_id, "an unlock was asked for");
    match decision {
        UnlockDecision::Go => None,
        UnlockDecision::AskFirst => Some(format!(
            "Nothing was unlocked yet. Unlocking '{device_id}' needs the person's go-ahead: ask \
             them now whether to unlock it, and call set_device_state again with locked=false \
             once they say yes in their next message, within two minutes."
        )),
        UnlockDecision::WaitForAnswer => Some(format!(
            "Nothing was unlocked: '{device_id}' unlocks only after the person answers in a new \
             message. Ask them, and wait for their reply."
        )),
        UnlockDecision::Refused => Some(format!(
            "Nothing was unlocked: '{device_id}' is unlocked only in a conversation, after the \
             person confirms. A schedule or an app's direct call cannot unlock a door."
        )),
    }
}

/// Unlock requests held for the person's answer. Process-wide, so a hold made in one turn is
/// there for the next however the server is cloned or registered.
static UNLOCK_HOLDS: LazyLock<UnlockHolds> = LazyLock::new(UnlockHolds::new);

/// Said to a guest when the device list can't be read: their access can't be checked without it.
const DEVICES_UNCHECKED: &str =
    "The devices can't be checked right now, so nothing was done. Try again in a moment.";

/// Whether this caller may use only the devices a guest was given, which needs the device list
/// to check: an unidentified speaker, an invited guest, or a member whose role could not be read.
fn held_to_guest_devices(scope: &ProfileScope, role: Option<Role>) -> bool {
    match scope {
        ProfileScope::Guest => true,
        ProfileScope::Owner(_) => matches!(role, Some(Role::Guest) | None),
        ProfileScope::Household => false,
    }
}

/// One `render_state` line; pond-desktop's `powerStateOf` (`devicePower.ts`) parses it.
fn state_line(name: &str, value: &str) -> String {
    format!("\n    {name}: {value}")
}

/// A device's current state, as the model reads it.
fn render_state(state: &DeviceState) -> String {
    if state.values.is_empty() {
        // Distinct from "off": the device reported nothing at all.
        return format!("{} reports nothing about its state.", state.device_id);
    }

    let mut out = format!("{} is:", state.device_id);
    for value in &state.values {
        out.push_str(&state_line(&value.name, &value.value));
    }
    out
}

/// The state an operation aims for: verbs and states are different words ("start" → "running").
fn state_intended_by(operation: &str) -> Option<&'static str> {
    match operation.to_ascii_lowercase().as_str() {
        "start" | "resume" => Some("running"),
        "stop" => Some("stopped"),
        "pause" => Some("paused"),
        _ => None,
    }
}

/// Whether Operational State defines this state; only such a state can contradict a verb.
fn is_standard_state(state: &str) -> bool {
    matches!(
        state.to_ascii_lowercase().as_str(),
        "stopped" | "running" | "paused" | "error"
    )
}

/// What an operation did, kept apart from what it was asked to do.
enum OperationNote {
    /// The device reached the state the verb asks for.
    Reached(String),
    Missed(String),
}

/// Report the state an operation reached, not the request: a device may accept Start and
/// stay Stopped (Google's Matter Virtual Device washer does). A miss is its own sentence.
fn render_operation(requested: &str, became: Option<&str>) -> OperationNote {
    let Some(became) = became else {
        // Nothing said about where it ended up: the request is all that is known.
        return OperationNote::Reached(format!("operation={requested}"));
    };

    let contradicted = match state_intended_by(requested) {
        Some(wanted) => is_standard_state(became) && !became.eq_ignore_ascii_case(wanted),
        None => false,
    };

    if contradicted {
        OperationNote::Missed(format!(
            "It was asked to {requested}, but reports being {became}."
        ))
    } else {
        OperationNote::Reached(format!("operation={became}"))
    }
}

/// A device's description as prose, not JSON, so the next tool call is obvious from it.
fn render_description(d: &DeviceDescription) -> String {
    let mut out = format!("{} ({})", d.device_id, device_type_label(&d.device_type));

    if d.capabilities.is_empty() {
        out.push_str("\n  Cannot be controlled — nothing to set on this device.");
    } else {
        out.push_str("\n  Accepts:");
        for capability in &d.capabilities {
            // The setting name is what tells an appliance's several `mode` capabilities apart.
            match &capability.setting {
                Some(setting) => out.push_str(&format!(
                    "\n    {} (setting: \"{}\") — {}",
                    capability.verb,
                    setting,
                    render_value(&capability.value)
                )),
                None => out.push_str(&format!(
                    "\n    {} — {}",
                    capability.verb,
                    render_value(&capability.value)
                )),
            }
        }
    }

    if d.sensors.is_empty() {
        out.push_str("\n  Measures: nothing.");
    } else {
        out.push_str("\n  Measures:");
        for sensor in &d.sensors {
            out.push_str(&format!("\n    {} ({})", sensor.sensor_type, sensor.unit));
        }
    }

    // Its own heading, neither Accepts nor Measures, so the agent never tries to set these.
    if !d.states.is_empty() {
        out.push_str("\n  Reports, and cannot be told to change:");
        for state in &d.states {
            out.push_str(&format!(
                "\n    {} — {}",
                state.name,
                render_value(&state.value)
            ));
        }
    }

    // Only when present (rarely), or every description pays for an empty line. It must say
    // both that the control exists and that nothing here can drive it.
    if !d.vendor_clusters.is_empty() {
        out.push_str(
            "\n  Has manufacturer-specific controls that cannot be named or driven from \
             here — the maker's own app is the only thing that can set them:",
        );
        for vendor in &d.vendor_clusters {
            out.push_str(&format!(
                "\n    cluster 0x{:08x} on endpoint {}",
                vendor.cluster_id, vendor.endpoint
            ));
        }
    }

    out
}

fn render_value(value: &ValueSpec) -> String {
    match value {
        ValueSpec::Boolean => "true or false".to_string(),
        ValueSpec::Percent => "0-100 percent".to_string(),
        ValueSpec::Color => "hue 0-360 with saturation 0-100".to_string(),
        ValueSpec::Enum { values } => format!("one of: {}", values.join(", ")),
        ValueSpec::Number {
            min,
            max,
            step,
            unit,
            when,
        } => {
            let unit = unit.as_deref().unwrap_or("");
            let range = match (min, max) {
                (Some(lo), Some(hi)) => format!("a number from {lo} to {hi} {unit}"),
                (Some(lo), None) => format!("a number from {lo} {unit}"),
                (None, Some(hi)) => format!("a number up to {hi} {unit}"),
                // No stated limits: say so rather than implying a range.
                (None, None) => format!("a number in {unit}"),
            };
            let range = range.trim_end().to_string();
            // The step is part of what's accepted: 50.5 into a whole-degree dishwasher is refused.
            let range = match step {
                Some(step) => format!("{range} in steps of {step}"),
                None => range,
            };
            // The condition travels with the range, so a quote of it stays accurate.
            match when {
                Some(when) => format!("{range} ({when})"),
                None => range,
            }
        }
    }
}

#[tool_router]
impl DeviceControlMcpServer {
    /// All tools, without constructing the server; the generated `tool_router()` is private.
    pub(crate) fn tool_defs() -> Vec<rmcp::model::Tool> {
        Self::tool_router().list_all()
    }

    pub fn new(
        control: Arc<dyn DeviceControlPort + Send + Sync>,
        registry: Arc<dyn DeviceRegistry + Send + Sync>,
        guest_room_access: Arc<dyn GuestRoomAccess + Send + Sync>,
        guest_device_access: Arc<dyn GuestDeviceAccess + Send + Sync>,
        profile_repo: Arc<dyn ProfileRepository + Send + Sync>,
    ) -> Self {
        Self {
            control,
            registry,
            guest_room_access,
            guest_device_access,
            profile_repo,
            last_action: None,
            turns: None,
            children: process_child_sessions(),
            tool_router: Self::tool_router(),
        }
    }

    /// Remembers each member's last command, so "undo"/"rudisha" can reverse it. Without this,
    /// commands still run, just nothing is kept to undo.
    pub fn with_last_action(mut self, repo: Arc<dyn LastActionRepository + Send + Sync>) -> Self {
        self.last_action = Some(repo);
        self
    }

    /// Resolves callers from these registries instead of the process's own -- for tests, which
    /// must not share live-turn state with the rest of the test binary.
    #[cfg(test)]
    fn with_registries(
        mut self,
        turns: Arc<TurnAuthorityRegistry>,
        children: Arc<ChildSessionRegistry>,
    ) -> Self {
        self.turns = Some(turns);
        self.children = children;
        self
    }

    #[tool(
        description = "What a device can do and measures: accepted verbs, the values each \
                       takes, its sensors. Consult before driving an unfamiliar device -- \
                       never probe by trying verbs. device_id: id, name, or a ref like \
                       \"the fan\"."
    )]
    async fn describe_device(
        &self,
        ctx: RequestContext<RoleServer>,
        params: Parameters<DescribeDeviceParams>,
    ) -> Result<CallToolResult, rmcp::model::ErrorData> {
        crate::set_current_tool("describe_device");
        let Parameters(p) = params;
        let device_id = p.device_id.trim();
        let (scope, role) = self.caller(&ctx).await;

        let device_id = match self
            .resolve_or_explain(device_id, "describe_device", &scope, role)
            .await
        {
            Ok(id) => id,
            Err(explanation) => return Ok(explanation),
        };

        match self.control.describe(&device_id).await {
            Ok(description) => Ok(CallToolResult::success(vec![ContentBlock::text(
                render_description(&description),
            )])),
            Err(e) => Ok(guidance(format!("Couldn't describe '{device_id}': {e}"))),
        }
    }

    #[tool(
        description = "What a device currently is: on/off, each setting's value, running or \
                       not. Answer state questions with this, never by driving the device. \
                       Names match describe_device. device_id: id, name, or a ref like \
                       \"the washer\"."
    )]
    async fn get_device_state(
        &self,
        ctx: RequestContext<RoleServer>,
        params: Parameters<DescribeDeviceParams>,
    ) -> Result<CallToolResult, rmcp::model::ErrorData> {
        crate::set_current_tool("get_device_state");
        let Parameters(p) = params;
        let (scope, role) = self.caller(&ctx).await;

        let device_id = match self
            .resolve_or_explain(p.device_id.trim(), "get_device_state", &scope, role)
            .await
        {
            Ok(id) => id,
            Err(explanation) => return Ok(explanation),
        };

        match self.control.state(&device_id).await {
            Ok(state) => Ok(CallToolResult::success(vec![ContentBlock::text(
                render_state(&state),
            )])),
            Err(e) => Ok(guidance(format!("Couldn't read '{device_id}': {e}"))),
        }
    }

    #[tool(
        description = "Set smart-device state: power, brightness, target_temp, lock, colour, fan, position, tilt, valve. device_id: id, name, or natural ref like \"the light\". An unlock first only asks: call again once the person says yes in a new message. A device you cannot find is not set up yet — say so rather than guessing."
    )]
    async fn set_device_state(
        &self,
        ctx: RequestContext<RoleServer>,
        params: Parameters<SetDeviceStateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (scope, role) = self.caller(&ctx).await;
        let unlock = self.unlock_caller(&ctx);
        self.run_set_device_state(&ctx.meta, &scope, role, &unlock, params.0)
            .await
    }

    /// The body of `set_device_state`, apart from the rmcp wrapper so tests can call it.
    pub async fn run_set_device_state(
        &self,
        meta: &RequestMetaObject,
        scope: &ProfileScope,
        role: Option<Role>,
        unlock: &UnlockCaller,
        p: SetDeviceStateParams,
    ) -> Result<CallToolResult, ErrorData> {
        let device_id = p.device_id.trim();

        if device_id.is_empty() {
            return Ok(CallToolResult::success(vec![ContentBlock::text(
                "Which device? Provide `device_id` (the device name or id) plus what to change: \
                 power (on/off), brightness (0-100), target_temp (°C), or locked (true/false).",
            )]));
        }
        if p.power.is_none()
            && p.brightness.is_none()
            && p.target_temp.is_none()
            && p.locked.is_none()
            && p.hue.is_none()
            && p.saturation.is_none()
            && p.color_temp.is_none()
            && p.volume.is_none()
            && p.fan_speed.is_none()
            && p.fan_mode.is_none()
            && p.setting.is_none()
            && p.operation.is_none()
            && p.position.is_none()
            && p.tilt.is_none()
            && p.valve.is_none()
        {
            return Ok(CallToolResult::success(vec![ContentBlock::text(format!(
                "No change requested for '{device_id}'. Specify one of: power (on/off), \
                 brightness (0-100), target_temp (°C), locked (true/false), hue (0-360) + \
                 saturation (0-100), color_temp (kelvin, e.g. 2700 for warm white), \
                 volume (0-100, a speaker's level), \
                 fan_speed (0-100), fan_mode (off/low/medium/high/on/auto/\
                 smart), setting + setting_value (appliance settings such as a wash \
                 cycle or spin speed — see describe_device), operation (start/stop/\
                 pause/resume), position (0-100 percent open), tilt (0-100 percent \
                 open, for slats), or valve (true/false, to open or shut one)."
            ))]));
        }

        let device_id = match self.registry.list_devices().await {
            Ok(devices) => match resolve_device(device_id, &devices) {
                DeviceResolution::Resolved(id) => {
                    if let Some(denial) = self.guest_room_denial(&scope, &devices, &id).await {
                        return Ok(denial);
                    }
                    if let Some(denial) = self.guest_device_denial(&scope, role, &id).await {
                        return Ok(denial);
                    }
                    id
                }
                DeviceResolution::Ambiguous(names) => {
                    return Ok(guidance(format!(
                        "'{device_id}' matches several devices: {}. Which one?",
                        names.join(", ")
                    )));
                }
                DeviceResolution::NotFound => {
                    let known: Vec<String> = devices.iter().map(|d| d.name.clone()).collect();
                    return Ok(guidance(if known.is_empty() {
                        "No devices are registered yet.".to_string()
                    } else {
                        format!(
                            "No device matches '{device_id}'. Registered devices: {}.",
                            known.join(", ")
                        )
                    }));
                }
            },
            Err(e) => {
                // Registry down: pass the reference through; a backend may still understand it.
                tracing::warn!(error = %e, "device resolution unavailable; using raw id");
                if held_to_guest_devices(scope, role) {
                    return Ok(guidance(DEVICES_UNCHECKED.to_string()));
                }
                device_id.to_string()
            }
        };
        let device_id = device_id.as_str();

        if p.locked == Some(false) {
            if let Some(held) = unlock_held(unlock, device_id) {
                return Ok(guidance(held));
            }
        }

        // Who to remember this command for, and what the device was before it -- read now,
        // before anything changes, so undo has a "before" to restore. Either missing (no live
        // turn resolves to a member, or the backend can't report a typed state) just means this
        // command won't be undoable; it still runs.
        let owner_id = self
            .last_action
            .is_some()
            .then(|| self.owner_for(meta))
            .flatten();
        let before = match &owner_id {
            Some(_) => self.control.state_patch(device_id).await.ok(),
            None => None,
        };

        let mut applied: Vec<String> = Vec::new();
        // Anything the device declined to do, said in its own sentence.
        let mut notes: Vec<String> = Vec::new();
        // Only the fields this call actually changed, in the values the backend confirmed.
        let mut requested = DeviceStatePatch::default();

        if let Some(on) = p.power {
            match self.control.set_power(device_id, on).await {
                Ok(_) => {
                    applied.push(format!("power={}", if on { "on" } else { "off" }));
                    requested.on = Some(on);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set power on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(b) = p.brightness {
            let pct = b.min(100);
            match self.control.set_brightness(device_id, pct).await {
                Ok(_) => {
                    applied.push(format!("brightness={pct}%"));
                    requested.brightness = Some(pct);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set brightness on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(t) = p.target_temp {
            match self.control.set_target_temp(device_id, t).await {
                Ok(_) => {
                    applied.push(format!("target_temp={t}°C"));
                    requested.target_temp = Some(t);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set temperature on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(locked) = p.locked {
            match self.control.set_locked(device_id, locked).await {
                Ok(_) => {
                    applied.push(format!("locked={locked}"));
                    requested.locked = Some(locked);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't (un)lock '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(open) = p.valve {
            match self.control.set_valve(device_id, open).await {
                Ok(_) => {
                    applied.push(format!("valve={}", if open { "open" } else { "closed" }));
                    requested.valve = Some(open);
                }
                Err(e) => {
                    let asked = if open { "open" } else { "close" };
                    return Ok(device_failed(format!(
                        "Couldn't {asked} '{device_id}': {e}"
                    )));
                }
            }
        }
        // Hue and saturation are one action, so a missing half takes a default.
        if p.hue.is_some() || p.saturation.is_some() {
            let hue = p.hue.unwrap_or(0) % 360;
            let sat = p.saturation.unwrap_or(100).min(100);
            match self.control.set_color(device_id, hue, sat).await {
                Ok(_) => {
                    applied.push(format!("colour=hue {hue}°/sat {sat}%"));
                    requested.hue = Some(hue);
                    requested.saturation = Some(sat);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set colour on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(level) = p.volume {
            let pct = level.min(100);
            match self.control.set_volume(device_id, pct).await {
                Ok(_) => {
                    applied.push(format!("volume={pct}%"));
                    requested.volume = Some(pct);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set volume on '{device_id}': {e}"
                    )))
                }
            }
        }
        // Its own action, never substituted for hue: hue on a tunable-white bulb is rejected.
        if let Some(kelvin) = p.color_temp {
            match self.control.set_color_temp(device_id, kelvin).await {
                Ok(_) => {
                    applied.push(format!("color_temp={kelvin}K"));
                    requested.color_temp = Some(kelvin);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set colour temperature on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(speed) = p.fan_speed {
            let pct = speed.min(100);
            match self.control.set_fan_speed(device_id, pct).await {
                Ok(_) => {
                    applied.push(format!("fan_speed={pct}%"));
                    requested.fan_speed = Some(pct);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set fan speed on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(mode) = p.fan_mode.as_deref() {
            match self.control.set_fan_mode(device_id, mode).await {
                Ok(_) => {
                    applied.push(format!("fan_mode={mode}"));
                    requested.fan_mode = Some(mode.to_string());
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set fan mode on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(setting) = p.setting.as_deref() {
            // A setting without a value is a question: ask rather than guess the cycle.
            let Some(value) = p.setting_value.as_deref() else {
                return Ok(guidance(format!(
                    "Which value for '{setting}' on '{device_id}'? Pass setting_value. \
                     describe_device lists what it accepts."
                )));
            };
            match self.control.set_mode(device_id, setting, value).await {
                // Reported in the device's own label, which may differ from what was typed.
                Ok(outcome) => match outcome.applied.mode {
                    Some(mode) => {
                        applied.push(format!("{}={}", mode.setting, mode.value));
                        requested.mode = Some(mode);
                    }
                    None => {
                        applied.push(format!("{setting}={value}"));
                        requested.mode = Some(ModeChange {
                            setting: setting.to_string(),
                            value: value.to_string(),
                        });
                    }
                },
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set {setting} on '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(operation) = p.operation.as_deref() {
            match self.control.set_operation(device_id, operation).await {
                Ok(outcome) => {
                    match render_operation(operation, outcome.applied.operation.as_deref()) {
                        OperationNote::Reached(text) => {
                            applied.push(text);
                            requested.operation = Some(operation.to_string());
                        }
                        OperationNote::Missed(text) => notes.push(text),
                    }
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't {operation} '{device_id}': {e}"
                    )))
                }
            }
        }
        if let Some(open) = p.tilt {
            let pct = open.min(100);
            match self.control.set_tilt(device_id, pct).await {
                Ok(_) => {
                    applied.push(format!("tilt={pct}% open"));
                    requested.tilt = Some(pct);
                }
                Err(e) => return Ok(device_failed(format!("Couldn't tilt '{device_id}': {e}"))),
            }
        }

        if let Some(open) = p.position {
            let pct = open.min(100);
            match self.control.set_position(device_id, pct).await {
                Ok(_) => {
                    applied.push(format!("position={pct}% open"));
                    requested.position = Some(pct);
                }
                Err(e) => {
                    return Ok(device_failed(format!(
                        "Couldn't set position on '{device_id}': {e}"
                    )))
                }
            }
        }

        if applied.is_empty() && notes.is_empty() {
            // Nothing was asked for; don't report it as a change.
            return Ok(guidance(format!(
                "Nothing to set on '{device_id}' — no state was given. \
                 describe_device lists what it accepts."
            )));
        }

        // Best-effort: a device with nothing recorded, or no member to record it for, still ran
        // the command above -- it just won't be offered for "undo".
        if let (Some(owner_id), Some(last_action), Some(before)) =
            (&owner_id, &self.last_action, before)
        {
            let action = LastDeviceAction {
                device_id: device_id.to_string(),
                before: before.restricted_to(&requested),
                after: requested.clone(),
                recorded_at: Utc::now(),
            };
            if let Err(e) = last_action.record(owner_id, action).await {
                tracing::warn!(error = %e, device_id, "could not remember this command for undo");
            }
        }

        // Separate sentences: what took effect, then anything the device did not do.
        let mut message = if applied.is_empty() {
            String::new()
        } else {
            format!("Set {device_id}: {}.", applied.join(", "))
        };
        for note in notes {
            if !message.is_empty() {
                message.push(' ');
            }
            message.push_str(&note);
        }

        Ok(CallToolResult::success(vec![ContentBlock::text(message)]))
    }

    /// Replays every `Some` field of `patch` through the matching `set_*` call, continuing
    /// through the rest even where one fails. Kept separate from `run_set_device_state`'s own
    /// per-field matching, which stops at the first error: undo needs to know exactly how much
    /// of the reversal went through, not just the first problem.
    ///
    /// `patch.mode`/`patch.operation` aside, the fields line up with `set_*`'s own 1:1 verbs. A
    /// command's `operation` (start/stop/pause/resume) is never replayed here -- it names a
    /// transition, not a state, so there's nothing for undo to put it back to.
    async fn apply_patch(
        &self,
        device_id: &str,
        patch: &DeviceStatePatch,
    ) -> (Vec<String>, Vec<String>) {
        let mut applied = Vec::new();
        let mut failed = Vec::new();

        if let Some(on) = patch.on {
            match self.control.set_power(device_id, on).await {
                Ok(_) => applied.push(format!("power={}", if on { "on" } else { "off" })),
                Err(e) => failed.push(format!("power ({e})")),
            }
        }
        if let Some(pct) = patch.brightness {
            match self.control.set_brightness(device_id, pct).await {
                Ok(_) => applied.push(format!("brightness={pct}%")),
                Err(e) => failed.push(format!("brightness ({e})")),
            }
        }
        if let Some(pct) = patch.volume {
            match self.control.set_volume(device_id, pct).await {
                Ok(_) => applied.push(format!("volume={pct}%")),
                Err(e) => failed.push(format!("volume ({e})")),
            }
        }
        if let Some(t) = patch.target_temp {
            match self.control.set_target_temp(device_id, t).await {
                Ok(_) => applied.push(format!("target_temp={t}°C")),
                Err(e) => failed.push(format!("target_temp ({e})")),
            }
        }
        match patch.locked {
            // Undo puts a door back as it was, except open: unlocking takes the person's
            // go-ahead, which an undo never asked for.
            Some(false) => {
                tracing::info!(target: "giap::trace", kind = "unlock_refused", device_id, reason = "undo", "undo did not unlock a door");
                failed
                    .push("lock (undo never unlocks a door; ask to unlock it instead)".to_string());
            }
            Some(true) => match self.control.set_locked(device_id, true).await {
                Ok(_) => applied.push("locked=true".to_string()),
                Err(e) => failed.push(format!("lock ({e})")),
            },
            None => {}
        }
        if patch.hue.is_some() || patch.saturation.is_some() {
            let hue = patch.hue.unwrap_or(0);
            let sat = patch.saturation.unwrap_or(100);
            match self.control.set_color(device_id, hue, sat).await {
                Ok(_) => applied.push(format!("colour=hue {hue}°/sat {sat}%")),
                Err(e) => failed.push(format!("colour ({e})")),
            }
        }
        if let Some(kelvin) = patch.color_temp {
            match self.control.set_color_temp(device_id, kelvin).await {
                Ok(_) => applied.push(format!("color_temp={kelvin}K")),
                Err(e) => failed.push(format!("color_temp ({e})")),
            }
        }
        if let Some(pct) = patch.fan_speed {
            match self.control.set_fan_speed(device_id, pct).await {
                Ok(_) => applied.push(format!("fan_speed={pct}%")),
                Err(e) => failed.push(format!("fan_speed ({e})")),
            }
        }
        if let Some(mode) = patch.fan_mode.as_deref() {
            match self.control.set_fan_mode(device_id, mode).await {
                Ok(_) => applied.push(format!("fan_mode={mode}")),
                Err(e) => failed.push(format!("fan_mode ({e})")),
            }
        }
        if let Some(pct) = patch.position {
            match self.control.set_position(device_id, pct).await {
                Ok(_) => applied.push(format!("position={pct}% open")),
                Err(e) => failed.push(format!("position ({e})")),
            }
        }
        if let Some(pct) = patch.tilt {
            match self.control.set_tilt(device_id, pct).await {
                Ok(_) => applied.push(format!("tilt={pct}% open")),
                Err(e) => failed.push(format!("tilt ({e})")),
            }
        }
        if let Some(open) = patch.valve {
            match self.control.set_valve(device_id, open).await {
                Ok(_) => applied.push(format!("valve={}", if open { "open" } else { "closed" })),
                Err(e) => failed.push(format!("valve ({e})")),
            }
        }
        if let Some(mode) = &patch.mode {
            match self
                .control
                .set_mode(device_id, &mode.setting, &mode.value)
                .await
            {
                Ok(_) => applied.push(format!("{}={}", mode.setting, mode.value)),
                Err(e) => failed.push(format!("{} ({e})", mode.setting)),
            }
        }

        (applied, failed)
    }

    #[tool(
        description = "Reverses the asking member's own most recent device change (power, \
                       brightness, lock, colour, fan, position...) back to what it was right \
                       before. Only one step back, and only their own last command -- undoing \
                       twice in a row finds nothing left to undo rather than redoing it. Call \
                       it with no arguments: it finds their last change itself."
    )]
    async fn undo_last_action(
        &self,
        ctx: RequestContext<RoleServer>,
        _params: Parameters<UndoLastActionParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run_undo_last_action(&ctx.meta).await
    }

    /// The body of `undo_last_action`, apart from the rmcp wrapper so tests can call it.
    pub async fn run_undo_last_action(
        &self,
        meta: &RequestMetaObject,
    ) -> Result<CallToolResult, ErrorData> {
        let Some(last_action) = self.last_action.clone() else {
            return Ok(guidance("There's nothing to undo.".to_string()));
        };
        let Some(owner_id) = self.owner_for(meta) else {
            return Ok(guidance(
                "I can't tell who's asking, so there's nothing for me to undo.".to_string(),
            ));
        };
        let action = match last_action.last_for(&owner_id).await {
            Ok(Some(action)) => action,
            Ok(None) => return Ok(guidance("There's nothing to undo.".to_string())),
            Err(e) => return Ok(guidance(format!("Couldn't look up what to undo: {e}"))),
        };

        let (applied, failed) = self.apply_patch(&action.device_id, &action.before).await;

        if failed.is_empty() {
            // Fully reversed: forget it, so a second "undo" right after finds nothing rather
            // than undoing the undo.
            if let Err(e) = last_action.clear(&owner_id).await {
                tracing::warn!(
                    error = %e,
                    device_id = %action.device_id,
                    "undo succeeded but could not forget it"
                );
            }
            let message = if applied.is_empty() {
                format!("Nothing to undo on '{}'.", action.device_id)
            } else {
                format!(
                    "Undid the last command on {}: {}.",
                    action.device_id,
                    applied.join(", ")
                )
            };
            Ok(CallToolResult::success(vec![ContentBlock::text(message)]))
        } else {
            // Left in place on purpose: part of the reversal didn't take, so the record still
            // has something correct to retry from instead of this looking already handled.
            let mut message = format!(
                "Could only partly undo the last command on '{}'",
                action.device_id
            );
            if !applied.is_empty() {
                message.push_str(&format!(" (reverted {})", applied.join(", ")));
            }
            message.push_str(&format!(": {} didn't take.", failed.join("; ")));
            Ok(guidance(message))
        }
    }
}

/// Error-as-guidance: the LLM reads this and adapts (per the MCP server standard).
fn guidance(msg: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(msg)])
}

/// A command the device refused or never got: no other tool can fix it (the MCP server standard's
/// error case), and `/tools/invoke` keeps no reply for it, so a resent tap tries the device again.
fn device_failed(msg: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(msg)])
}

// ── Natural device resolution (pure, unit-tested) ────────────────────────────

/// Outcome of resolving a user/LLM device reference against the registry.
#[derive(Debug, PartialEq)]
pub(crate) enum DeviceResolution {
    /// The registered id to hand to the control backend.
    Resolved(String),
    /// Multiple devices plausibly match — names for a disambiguation prompt.
    Ambiguous(Vec<String>),
    NotFound,
}

/// Lowercase, drop a leading "the "/"my " and a plural 's' ("the lights" → "light").
fn normalize_reference(input: &str) -> String {
    let lower = input.trim().to_lowercase();
    let stripped = lower
        .strip_prefix("the ")
        .or_else(|| lower.strip_prefix("my "))
        .unwrap_or(&lower);
    stripped.strip_suffix('s').unwrap_or(stripped).to_string()
}

/// Resolve `input` to a device id by the first tier with hits: exact id, exact name
/// (case-insensitive), name containing it, then device type. Several hits are ambiguous.
pub(crate) fn resolve_device(input: &str, devices: &[Device]) -> DeviceResolution {
    let raw = input.trim();
    if let Some(device) = devices.iter().find(|d| d.id == raw) {
        return DeviceResolution::Resolved(device.id.clone());
    }

    let lower = raw.to_lowercase();
    let tiers: [Vec<&Device>; 3] = [
        devices
            .iter()
            .filter(|d| d.name.to_lowercase() == lower)
            .collect(),
        devices
            .iter()
            .filter(|d| d.name.to_lowercase().contains(&lower))
            .collect(),
        devices
            .iter()
            .filter(|d| d.device_type.to_lowercase() == normalize_reference(raw))
            .collect(),
    ];
    for tier in tiers {
        match tier.as_slice() {
            [] => continue,
            [device] => return DeviceResolution::Resolved(device.id.clone()),
            many => {
                return DeviceResolution::Ambiguous(many.iter().map(|d| d.name.clone()).collect())
            }
        }
    }
    DeviceResolution::NotFound
}

#[tool_handler]
impl ServerHandler for DeviceControlMcpServer {
    fn get_info(&self) -> ServerConfig {
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_protocol_version(ProtocolVersion::V_2024_11_05)
            .with_server_info(Implementation::new(
                "giap-device-control",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "GIAP Device Control MCP server — actuate smart devices.\n\n\
                 Tool: set_device_state (power on/off, brightness 0-100, target_temp °C, \
                 lock/unlock). device_id accepts the registered id, the device name, or a \
                 natural reference like \"the light\"; plus the field(s) to change.",
            )
    }
}

// ── Static deps + spawn function for Goose builtin registry ──────────────────

use std::sync::OnceLock;
use tokio::io::DuplexStream;

struct DeviceControlDeps {
    control: Arc<dyn DeviceControlPort + Send + Sync>,
    registry: Arc<dyn DeviceRegistry + Send + Sync>,
    guest_room_access: Arc<dyn GuestRoomAccess + Send + Sync>,
    guest_device_access: Arc<dyn GuestDeviceAccess + Send + Sync>,
    profile_repo: Arc<dyn ProfileRepository + Send + Sync>,
    last_action: Arc<dyn LastActionRepository + Send + Sync>,
}

static DEVICE_CONTROL_DEPS: OnceLock<DeviceControlDeps> = OnceLock::new();

/// Initialize device-control server dependencies. Call once at startup.
pub fn init_device_control_deps(
    control: Arc<dyn DeviceControlPort + Send + Sync>,
    registry: Arc<dyn DeviceRegistry + Send + Sync>,
    guest_room_access: Arc<dyn GuestRoomAccess + Send + Sync>,
    guest_device_access: Arc<dyn GuestDeviceAccess + Send + Sync>,
    profile_repo: Arc<dyn ProfileRepository + Send + Sync>,
    last_action: Arc<dyn LastActionRepository + Send + Sync>,
) {
    let _ = DEVICE_CONTROL_DEPS.set(DeviceControlDeps {
        control,
        registry,
        guest_room_access,
        guest_device_access,
        profile_repo,
        last_action,
    });
}

/// Spawn function compatible with Goose's `SpawnServerFn` type.
pub fn spawn_device_control_server(reader: DuplexStream, writer: DuplexStream) {
    // No deps = this binary didn't install this family: skip, as a panic kills every builtin.
    let Some(deps) = DEVICE_CONTROL_DEPS.get() else {
        tracing::error!(
            "spawn_device_control_server called before init_device_control_deps — extension will not start"
        );
        return;
    };
    let server = DeviceControlMcpServer::new(
        deps.control.clone(),
        deps.registry.clone(),
        deps.guest_room_access.clone(),
        deps.guest_device_access.clone(),
        deps.profile_repo.clone(),
    )
    .with_last_action(deps.last_action.clone());
    crate::serve_builtin("giap-device-control", server, reader, writer);
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use pond_core::user_data::ports::device_control::{
        DeviceControlOutcome, DeviceStatePatch, StateValue,
    };
    use std::sync::Mutex;
    use OperationNote::{Missed, Reached};

    use pond_core::user_data::ports::device_control::{
        Capability, SensorSpec, StateSpec, VendorCluster,
    };

    #[test]
    fn a_state_line_is_the_shape_the_desktop_parses() {
        // Parsed by `powerStateOf` in pond-desktop's `devicePower.ts`: change both together.
        assert_eq!(state_line("power", "on"), "\n    power: on");

        let rendered = render_state(&DeviceState {
            device_id: "matter-2".to_string(),
            values: vec![
                StateValue {
                    name: "power".to_string(),
                    value: "on".to_string(),
                },
                StateValue {
                    name: "brightness".to_string(),
                    value: "50%".to_string(),
                },
            ],
        });
        assert_eq!(rendered, "matter-2 is:\n    power: on\n    brightness: 50%");
    }

    fn spec(verb: &str, value: ValueSpec) -> Capability {
        Capability {
            verb: verb.to_string(),
            setting: None,
            value,
        }
    }

    /// One of several capabilities sharing a verb, told apart by its setting name.
    fn setting_spec(verb: &str, setting: &str, value: ValueSpec) -> Capability {
        Capability {
            verb: verb.to_string(),
            setting: Some(setting.to_string()),
            value,
        }
    }

    #[test]
    fn capabilities_sharing_a_verb_are_told_apart_by_their_setting() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-1".into(),
            device_type: "appliance".into(),
            capabilities: vec![
                spec("power", ValueSpec::Boolean),
                setting_spec(
                    "mode",
                    "laundry washer mode",
                    ValueSpec::Enum {
                        values: vec!["Normal".into(), "Heavy".into()],
                    },
                ),
                setting_spec(
                    "mode",
                    "spin speed",
                    ValueSpec::Enum {
                        values: vec!["Off".into(), "High".into()],
                    },
                ),
            ],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });

        // The model passes this name to `set_device_state`, so it must be in the text.
        assert!(
            rendered.contains(r#"mode (setting: "laundry washer mode") — one of: Normal, Heavy"#),
            "{rendered}"
        );
        assert!(
            rendered.contains(r#"mode (setting: "spin speed") — one of: Off, High"#),
            "{rendered}"
        );
        // A verb a device can only have one of stays unadorned.
        assert!(rendered.contains("power — true or false"), "{rendered}");
    }

    #[test]
    fn a_description_names_the_values_a_device_accepts() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-18".into(),
            device_type: "fan".into(),
            capabilities: vec![
                spec("power", ValueSpec::Boolean),
                spec("fan_speed", ValueSpec::Percent),
                spec(
                    "fan_mode",
                    ValueSpec::Enum {
                        values: vec!["off".into(), "low".into(), "high".into()],
                    },
                ),
            ],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });

        assert!(rendered.contains("matter-18 (fan)"), "{rendered}");
        // Without the modes, "fan_mode" leaves the model guessing which words are accepted.
        assert!(rendered.contains("one of: off, low, high"), "{rendered}");
        assert!(rendered.contains("0-100 percent"), "{rendered}");
        assert!(rendered.contains("Measures: nothing."), "{rendered}");
    }

    #[test]
    fn a_stated_range_is_shown_and_an_unstated_one_is_not_invented() {
        let stated = render_description(&DeviceDescription {
            device_id: "matter-30".into(),
            device_type: "thermostat".into(),
            capabilities: vec![spec(
                "target_temp",
                ValueSpec::Number {
                    min: Some(7.0),
                    max: Some(30.0),
                    step: None,
                    unit: Some("C".into()),
                    when: None,
                },
            )],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });
        assert!(stated.contains("from 7 to 30 C"), "{stated}");

        let silent = render_description(&DeviceDescription {
            device_id: "matter-31".into(),
            device_type: "thermostat".into(),
            capabilities: vec![spec(
                "target_temp",
                ValueSpec::Number {
                    min: None,
                    max: None,
                    step: None,
                    unit: Some("C".into()),
                    when: None,
                },
            )],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });
        assert!(silent.contains("a number in C"), "{silent}");
        assert!(!silent.contains("from"), "no range is implied: {silent}");
    }

    #[test]
    fn a_sensor_lists_what_it_measures_with_units() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-40".into(),
            device_type: "sensor".into(),
            capabilities: vec![],
            sensors: vec![
                SensorSpec {
                    sensor_type: "carbon_dioxide".into(),
                    unit: "ppm".into(),
                },
                SensorSpec {
                    sensor_type: "pm2_5".into(),
                    unit: "ug/m3".into(),
                },
            ],
            vendor_clusters: vec![],
            states: vec![],
        });

        assert!(rendered.contains("carbon_dioxide (ppm)"), "{rendered}");
        assert!(rendered.contains("pm2_5 (ug/m3)"), "{rendered}");
        assert!(rendered.contains("Cannot be controlled"), "{rendered}");
    }

    #[test]
    fn a_conditional_range_carries_its_condition() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-1".into(),
            device_type: "thermostat".into(),
            capabilities: vec![Capability {
                verb: "target_temp".into(),
                setting: None,
                value: ValueSpec::Number {
                    min: Some(7.0),
                    max: Some(23.5),
                    step: None,
                    unit: Some("C".into()),
                    when: Some(
                        "while heating; this device reaches 7 to 32 C across its modes".into(),
                    ),
                },
            }],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });

        assert!(rendered.contains("a number from 7 to 23.5 C"), "{rendered}");
        // Both halves: what it is true of, and what the device can still reach.
        assert!(rendered.contains("(while heating"), "{rendered}");
        assert!(rendered.contains("reaches 7 to 32 C"), "{rendered}");
    }

    /// Anything whose limits do not move says nothing extra.
    #[test]
    fn an_unconditional_range_reads_as_it_did() {
        let rendered = render_value(&ValueSpec::Number {
            min: Some(0.0),
            max: Some(100.0),
            step: None,
            unit: Some("%".into()),
            when: None,
        });
        assert_eq!(rendered, "a number from 0 to 100 %");
    }

    #[test]
    fn a_state_reads_as_names_that_can_be_set() {
        let rendered = render_state(&DeviceState {
            device_id: "matter-1".into(),
            values: vec![
                StateValue {
                    name: "power".into(),
                    value: "on".into(),
                },
                StateValue {
                    name: "spin speed".into(),
                    value: "High".into(),
                },
                StateValue {
                    name: "operation".into(),
                    value: "running".into(),
                },
            ],
        });

        assert!(rendered.contains("power: on"), "{rendered}");
        // Named as describe_device names it, so no second lookup is needed to change it.
        assert!(rendered.contains("spin speed: High"), "{rendered}");
        assert!(rendered.contains("operation: running"), "{rendered}");
    }

    #[test]
    fn a_silent_device_says_so_rather_than_rendering_an_empty_list() {
        let rendered = render_state(&DeviceState {
            device_id: "matter-9".into(),
            values: vec![],
        });
        assert!(
            rendered.contains("reports nothing about its state"),
            "{rendered}"
        );
    }

    #[test]
    fn an_operation_reports_the_state_reached_not_the_one_requested() {
        // The Matter Virtual Device washer accepts Start and stays Stopped.
        let Missed(text) = render_operation("start", Some("stopped")) else {
            panic!("a washer that stayed stopped is not a reached state");
        };
        assert_eq!(text, "It was asked to start, but reports being stopped.");

        let Missed(text) = render_operation("pause", Some("running")) else {
            panic!("still running is not a completed pause");
        };
        assert_eq!(text, "It was asked to pause, but reports being running.");

        // A verb and its resulting state are different words for one success.
        for (verb, state, expected) in [
            ("start", "running", "operation=running"),
            ("stop", "stopped", "operation=stopped"),
            ("resume", "running", "operation=running"),
            // A device's own word for its state is accepted, not read as a miss.
            ("start", "washing", "operation=washing"),
        ] {
            let Reached(text) = render_operation(verb, Some(state)) else {
                panic!("{verb} -> {state} should read as reached");
            };
            assert_eq!(text, expected);
        }

        // Nothing said about where it ended up: the request is all that is known.
        let Reached(text) = render_operation("stop", None) else {
            panic!("an unstated result is not a miss");
        };
        assert_eq!(text, "operation=stop");
    }

    struct StubControl;
    #[async_trait]
    impl DeviceControlPort for StubControl {
        async fn set_power(&self, id: &str, on: bool) -> anyhow::Result<DeviceControlOutcome> {
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    on: Some(on),
                    ..Default::default()
                },
            ))
        }
        async fn set_brightness(
            &self,
            id: &str,
            percent: u8,
        ) -> anyhow::Result<DeviceControlOutcome> {
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    brightness: Some(percent),
                    ..Default::default()
                },
            ))
        }
        async fn set_target_temp(
            &self,
            id: &str,
            celsius: f32,
        ) -> anyhow::Result<DeviceControlOutcome> {
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    target_temp: Some(celsius),
                    ..Default::default()
                },
            ))
        }
        async fn set_locked(&self, id: &str, locked: bool) -> anyhow::Result<DeviceControlOutcome> {
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    locked: Some(locked),
                    ..Default::default()
                },
            ))
        }
    }

    /// Local stub: pond-core's mocks are feature-gated.
    struct EmptyRegistry;
    #[async_trait]
    impl DeviceRegistry for EmptyRegistry {
        async fn register(
            &self,
            _: pond_core::user_data::ports::device_registry::RegisterDeviceRequest,
        ) -> anyhow::Result<Device> {
            anyhow::bail!("not used")
        }
        async fn list_devices(&self) -> anyhow::Result<Vec<Device>> {
            Ok(vec![])
        }
        async fn get_device(&self, _: &str) -> anyhow::Result<Option<Device>> {
            Ok(None)
        }
        async fn unregister(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        async fn heartbeat(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn test_server() -> DeviceControlMcpServer {
        DeviceControlMcpServer::new(
            Arc::new(StubControl),
            Arc::new(EmptyRegistry),
            Arc::new(pond_core::user_data::mocks::mock_guest_room_access::MockGuestRoomAccess),
            Arc::new(pond_core::user_data::mocks::mock_guest_device_access::MockGuestDeviceAccess),
            Arc::new(pond_core::user_data::mocks::mock_profile::MockProfileRepository::new()),
        )
    }

    #[test]
    fn server_constructs() {
        let _server = test_server();
    }

    // ── resolve_device: natural references → registered ids ─────────────────

    fn device(id: &str, name: &str, device_type: &str) -> Device {
        Device {
            id: id.to_string(),
            name: name.to_string(),
            device_type: device_type.to_string(),
            hostname: None,
            ip_address: None,
            capabilities: vec![],
            registered_at: "2026-01-01T00:00:00Z".to_string(),
            last_seen: None,
            is_online: true,
            room_id: None,
        }
    }

    #[test]
    fn the_light_resolves_by_type_when_unique() {
        let devices = [
            device("matter-2", "Living Room Light", "light"),
            device("matter-9", "Front Door", "lock"),
        ];
        for spoken in ["the light", "light", "The Lights", "my light"] {
            assert_eq!(
                resolve_device(spoken, &devices),
                DeviceResolution::Resolved("matter-2".into()),
                "failed for {spoken:?}"
            );
        }
    }

    #[test]
    fn ids_names_and_partial_names_resolve_in_tier_order() {
        let devices = [
            device("matter-2", "Living Room Light", "light"),
            device("matter-3", "Bedroom Light", "light"),
        ];
        // Exact id always wins.
        assert_eq!(
            resolve_device("matter-3", &devices),
            DeviceResolution::Resolved("matter-3".into())
        );
        // Case-insensitive exact name.
        assert_eq!(
            resolve_device("living room light", &devices),
            DeviceResolution::Resolved("matter-2".into())
        );
        // Unique partial name.
        assert_eq!(
            resolve_device("bedroom", &devices),
            DeviceResolution::Resolved("matter-3".into())
        );
    }

    #[test]
    fn ambiguous_and_unknown_references_ask_instead_of_guessing() {
        let devices = [
            device("matter-2", "Living Room Light", "light"),
            device("matter-3", "Bedroom Light", "light"),
        ];
        // Two lights: "the light" must NOT pick one silently.
        match resolve_device("the light", &devices) {
            DeviceResolution::Ambiguous(names) => assert_eq!(names.len(), 2),
            other => panic!("expected ambiguity, got {other:?}"),
        }
        assert_eq!(
            resolve_device("the thermostat", &devices),
            DeviceResolution::NotFound
        );
    }

    #[test]
    fn a_control_that_cannot_be_driven_is_still_disclosed() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-31".into(),
            device_type: "light".into(),
            capabilities: vec![
                spec("power", ValueSpec::Boolean),
                spec("brightness", ValueSpec::Percent),
            ],
            sensors: vec![],
            vendor_clusters: vec![VendorCluster {
                cluster_id: 0xfff1_fc01,
                endpoint: 1,
            }],
            states: vec![],
        });

        // Both halves: naming the control without the caveat promises what can't be reached.
        assert!(
            rendered.contains("cluster 0xfff1fc01 on endpoint 1"),
            "{rendered}"
        );
        assert!(rendered.contains("cannot be named or driven"), "{rendered}");
        assert!(rendered.contains("the maker's own app"), "{rendered}");
        // Disclosure is not a capability. The verbs are what `set_device_state` accepts.
        assert!(rendered.contains("power — true or false"), "{rendered}");
        assert!(!rendered.contains("0xfff1fc01 — "), "{rendered}");
    }

    #[test]
    fn a_device_with_no_vendor_cluster_says_nothing_about_them() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-2".into(),
            device_type: "light".into(),
            capabilities: vec![spec("power", ValueSpec::Boolean)],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });

        assert!(!rendered.contains("manufacturer-specific"), "{rendered}");
        assert!(!rendered.contains("cluster"), "{rendered}");
    }

    #[test]
    fn a_reading_that_cannot_be_set_is_named_as_one() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-44".into(),
            device_type: "lock".into(),
            capabilities: vec![spec("locked", ValueSpec::Boolean)],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![
                StateSpec {
                    name: "door".into(),
                    value: ValueSpec::Enum {
                        values: vec!["open".into(), "closed".into(), "jammed".into()],
                    },
                },
                StateSpec {
                    name: "pin_required".into(),
                    value: ValueSpec::Enum {
                        values: vec!["required".into(), "not required".into()],
                    },
                },
            ],
        });

        assert!(
            rendered.contains("door — one of: open, closed, jammed"),
            "{rendered}"
        );
        assert!(
            rendered.contains("pin_required — one of: required, not required"),
            "{rendered}"
        );
        assert!(rendered.contains("cannot be told to change"), "{rendered}");
        // And it is not in Accepts, which is what `set_device_state` reads.
        let accepts = rendered.split("Reports").next().unwrap_or_default();
        assert!(!accepts.contains("pin_required"), "{rendered}");
    }

    #[test]
    fn a_device_that_reports_nothing_read_only_says_nothing_about_it() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-2".into(),
            device_type: "light".into(),
            capabilities: vec![spec("power", ValueSpec::Boolean)],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });

        assert!(!rendered.contains("Reports"), "{rendered}");
    }

    #[test]
    fn a_colour_temperature_range_reads_in_kelvin() {
        let rendered = render_description(&DeviceDescription {
            device_id: "matter-51".into(),
            device_type: "light".into(),
            capabilities: vec![
                spec("power", ValueSpec::Boolean),
                spec("color", ValueSpec::Color),
                spec(
                    "color_temp",
                    ValueSpec::Number {
                        min: Some(2000.0),
                        max: Some(6536.0),
                        step: None,
                        unit: Some("K".into()),
                        when: None,
                    },
                ),
            ],
            sensors: vec![],
            vendor_clusters: vec![],
            states: vec![],
        });

        assert!(
            rendered.contains("color_temp — a number from 2000 to 6536 K"),
            "{rendered}"
        );
        // Named separately: a white cannot be asked for as a hue.
        assert!(
            rendered.contains("color — hue 0-360 with saturation 0-100"),
            "{rendered}"
        );
    }

    #[test]
    fn colour_temperature_is_a_thing_the_tool_accepts() {
        let p: SetDeviceStateParams =
            serde_json::from_str(r#"{"device_id":"lamp","color_temp":2700}"#).unwrap();
        assert_eq!(p.color_temp, Some(2700));
        assert!(p.hue.is_none() && p.saturation.is_none());
    }

    #[test]
    fn params_default_from_empty_object() {
        let p: SetDeviceStateParams = serde_json::from_str("{}").unwrap();
        assert!(p.device_id.is_empty());
        assert!(p.power.is_none());
    }

    #[test]
    fn params_absorb_unexpected_fields() {
        let p: SetDeviceStateParams =
            serde_json::from_str(r#"{"device_id":"lamp","power":true,"surprise":1}"#).unwrap();
        assert_eq!(p.device_id, "lamp");
        assert_eq!(p.power, Some(true));
        assert!(p.extra.contains_key("surprise"));
    }

    // ── Guest room scoping ────────────────────────────────────────────────────

    struct OneLightInKitchen;
    #[async_trait]
    impl DeviceRegistry for OneLightInKitchen {
        async fn register(
            &self,
            _: pond_core::user_data::ports::device_registry::RegisterDeviceRequest,
        ) -> anyhow::Result<Device> {
            anyhow::bail!("not used")
        }
        async fn list_devices(&self) -> anyhow::Result<Vec<Device>> {
            Ok(vec![Device {
                id: "lamp".into(),
                name: "Lamp".into(),
                device_type: "light".into(),
                hostname: None,
                ip_address: None,
                capabilities: vec![],
                registered_at: String::new(),
                last_seen: None,
                is_online: true,
                room_id: Some("room-1".into()),
            }])
        }
        async fn get_device(&self, _: &str) -> anyhow::Result<Option<Device>> {
            Ok(None)
        }
        async fn unregister(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        async fn heartbeat(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    // ── Remembering a command, for "undo" ────────────────────────────────────

    struct OneDevice(Device);
    #[async_trait]
    impl DeviceRegistry for OneDevice {
        async fn register(
            &self,
            _: pond_core::user_data::ports::device_registry::RegisterDeviceRequest,
        ) -> anyhow::Result<Device> {
            anyhow::bail!("not used")
        }
        async fn list_devices(&self) -> anyhow::Result<Vec<Device>> {
            Ok(vec![self.0.clone()])
        }
        async fn get_device(&self, _: &str) -> anyhow::Result<Option<Device>> {
            Ok(Some(self.0.clone()))
        }
        async fn unregister(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        async fn heartbeat(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
    }

    struct FixedGuestAccess(std::collections::HashSet<String>);
    #[async_trait]
    impl GuestRoomAccess for FixedGuestAccess {
        async fn set_guest_accessible(&self, _: &str, _: bool) -> anyhow::Result<()> {
            Ok(())
        }
        async fn accessible_room_ids(&self) -> anyhow::Result<std::collections::HashSet<String>> {
            Ok(self.0.clone())
        }
        async fn is_guest_accessible(&self, room_id: &str) -> anyhow::Result<bool> {
            Ok(self.0.contains(room_id))
        }
    }

    fn server_with_lamp(guest_accessible_rooms: &[&str]) -> DeviceControlMcpServer {
        DeviceControlMcpServer::new(
            Arc::new(StubControl),
            Arc::new(OneLightInKitchen),
            Arc::new(FixedGuestAccess(
                guest_accessible_rooms
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            )),
            Arc::new(pond_core::user_data::mocks::mock_guest_device_access::MockGuestDeviceAccess),
            Arc::new(pond_core::user_data::mocks::mock_profile::MockProfileRepository::new()),
        )
    }

    async fn make_ctx(server: DeviceControlMcpServer) -> RequestContext<RoleServer> {
        use rmcp::model::RequestId;
        use rmcp::service::serve_directly;

        let (_client, stream) = tokio::io::duplex(64);
        let running = serve_directly(server, stream, None);
        RequestContext::new(RequestId::Number(0), running.peer().clone())
    }

    fn tool_text(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|c| c.as_text().map(|t| t.text.clone()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[tokio::test]
    async fn a_guest_is_refused_a_device_outside_its_granted_rooms() {
        let server = server_with_lamp(&[]);
        let mut ctx = make_ctx(server.clone()).await;
        ctx.extensions.insert(ProfileScope::Guest);
        let result = server
            .set_device_state(
                ctx,
                Parameters(SetDeviceStateParams {
                    device_id: "lamp".into(),
                    power: Some(true),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        let text = tool_text(&result);
        assert!(
            text.contains("isn't in a room guests can use"),
            "expected a denial, got: {text}"
        );
    }

    fn meta_for(session: &str) -> RequestMetaObject {
        let mut m = RequestMetaObject::new();
        m.0.insert(
            crate::session_meta::SESSION_ID_META_KEY.to_string(),
            serde_json::Value::String(session.to_string()),
        );
        m
    }

    /// Publishes a live turn naming `scope` as the speaker; hold the returned lease or the turn
    /// reads as ended and the call resolves nobody.
    fn turn_as(
        turns: &Arc<TurnAuthorityRegistry>,
        session: &str,
        scope: pond_core::user_data::domain::profile::ProfileScope,
    ) -> pond_core::shared::services::turn_authority::TurnAuthorityLease {
        turns.publish(
            session,
            pond_core::shared::domain::orchestration::DelegationAuthority::for_turn(
                session.to_string(),
                scope,
                ["giap-device-control__set_device_state"],
            ),
            Default::default(),
        )
    }

    #[tokio::test]
    async fn an_identified_members_command_is_remembered_with_its_before_state() {
        use pond_core::user_data::domain::profile::ProfileScope;
        use pond_core::user_data::mocks::mock_device_control::RecordingDeviceControl;
        use pond_core::user_data::mocks::mock_last_action::MockLastActionRepository;

        let control = Arc::new(RecordingDeviceControl::default());
        control.set_power("lamp-1", false).await.unwrap(); // the state before the command under test

        let last_action = Arc::new(MockLastActionRepository::default());
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let children = Arc::new(ChildSessionRegistry::new());
        let server = unrestricted_server(
            control.clone(),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        )
        .with_last_action(last_action.clone())
        .with_registries(turns.clone(), children);

        let _lease = turn_as(&turns, "engine-amina", ProfileScope::Owner("amina".into()));
        server
            .run_set_device_state(
                &meta_for("engine-amina"),
                &ProfileScope::Household,
                None,
                &UnlockCaller::Unattended,
                SetDeviceStateParams {
                    device_id: "lamp-1".into(),
                    power: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let remembered = last_action.last_for("amina").await.unwrap().unwrap();
        assert_eq!(remembered.device_id, "lamp-1");
        assert_eq!(
            remembered.before,
            DeviceStatePatch {
                on: Some(false),
                ..Default::default()
            }
        );
        assert_eq!(
            remembered.after,
            DeviceStatePatch {
                on: Some(true),
                ..Default::default()
            }
        );
    }

    #[tokio::test]
    async fn a_guest_may_use_a_device_in_a_granted_room() {
        let server = server_with_lamp(&["room-1"]);
        let mut ctx = make_ctx(server.clone()).await;
        ctx.extensions.insert(ProfileScope::Guest);
        let result = server
            .set_device_state(
                ctx,
                Parameters(SetDeviceStateParams {
                    device_id: "lamp".into(),
                    power: Some(true),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        let text = tool_text(&result);
        assert!(text.contains("power=on"), "expected success, got: {text}");
    }

    #[tokio::test]
    async fn a_guests_denial_names_the_owner_to_ask() {
        use pond_core::user_data::domain::profile::CreateProfileRequest;
        use pond_core::user_data::ports::profile::ProfileRepository;

        let profiles: Arc<dyn ProfileRepository + Send + Sync> =
            Arc::new(pond_core::user_data::mocks::mock_profile::MockProfileRepository::new());
        // The first profile created in an empty household becomes its owner.
        profiles
            .create(CreateProfileRequest {
                display_name: "Ada".to_string(),
                avatar_emoji: "X".to_string(),
            })
            .await
            .unwrap();
        let guest = profiles
            .create(CreateProfileRequest {
                display_name: "Visiting Friend".to_string(),
                avatar_emoji: "Y".to_string(),
            })
            .await
            .unwrap();
        profiles
            .set_role(&guest.id, Role::Guest, None)
            .await
            .unwrap();

        let server = DeviceControlMcpServer::new(
            Arc::new(StubControl),
            Arc::new(OneLightInKitchen),
            Arc::new(FixedGuestAccess(std::collections::HashSet::new())),
            Arc::new(pond_core::user_data::mocks::mock_guest_device_access::MockGuestDeviceAccess),
            profiles,
        );
        let mut ctx = make_ctx(server.clone()).await;
        ctx.extensions.insert(ProfileScope::Owner(guest.id));
        ctx.extensions.insert(Role::Guest);
        let result = server
            .set_device_state(
                ctx,
                Parameters(SetDeviceStateParams {
                    device_id: "lamp".into(),
                    power: Some(true),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        let text = tool_text(&result);
        assert!(
            text.contains("Ask Ada."),
            "expected the denial to name the owner, got: {text}"
        );
    }

    #[tokio::test]
    async fn a_household_member_ignores_guest_room_scoping() {
        let server = server_with_lamp(&[]);
        let mut ctx = make_ctx(server.clone()).await;
        ctx.extensions.insert(ProfileScope::Household);
        let result = server
            .set_device_state(
                ctx,
                Parameters(SetDeviceStateParams {
                    device_id: "lamp".into(),
                    power: Some(true),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        let text = tool_text(&result);
        assert!(text.contains("power=on"), "expected success, got: {text}");
    }

    // ── A turn's caller, as Goose's builtin path carries it: only `_meta` ─────

    /// A household of `names`, the first its owner; returns the repository and their ids.
    async fn household_of(
        names: &[&str],
    ) -> (Arc<dyn ProfileRepository + Send + Sync>, Vec<String>) {
        use pond_core::user_data::domain::profile::CreateProfileRequest;
        let profiles: Arc<dyn ProfileRepository + Send + Sync> =
            Arc::new(pond_core::user_data::mocks::mock_profile::MockProfileRepository::new());
        let mut ids = Vec::new();
        for name in names {
            let created = profiles
                .create(CreateProfileRequest {
                    display_name: name.to_string(),
                    avatar_emoji: "X".to_string(),
                })
                .await
                .unwrap();
            ids.push(created.id);
        }
        (profiles, ids)
    }

    fn lamp_server(
        registry: Arc<dyn DeviceRegistry + Send + Sync>,
        profiles: Arc<dyn ProfileRepository + Send + Sync>,
        turns: Arc<TurnAuthorityRegistry>,
    ) -> DeviceControlMcpServer {
        DeviceControlMcpServer::new(
            Arc::new(StubControl),
            registry,
            Arc::new(FixedGuestAccess(std::collections::HashSet::new())),
            Arc::new(pond_core::user_data::mocks::mock_guest_device_access::MockGuestDeviceAccess),
            profiles,
        )
        .with_registries(turns, Arc::new(ChildSessionRegistry::new()))
    }

    /// Turns the lamp on as the call from `session` would arrive from Goose: no extensions.
    async fn lamp_on_from(server: &DeviceControlMcpServer, session: &str) -> String {
        let mut ctx = make_ctx(server.clone()).await;
        ctx.meta = meta_for(session);
        let result = server
            .set_device_state(
                ctx,
                Parameters(SetDeviceStateParams {
                    device_id: "lamp".into(),
                    power: Some(true),
                    ..Default::default()
                }),
            )
            .await
            .unwrap();
        tool_text(&result)
    }

    #[tokio::test]
    async fn a_guest_turn_is_held_to_the_guest_rooms() {
        let (profiles, _) = household_of(&["Jerry", "Liz"]).await;
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = lamp_server(Arc::new(OneLightInKitchen), profiles, turns.clone());
        let _lease = turn_as(&turns, "engine-guest", ProfileScope::Guest);

        let text = lamp_on_from(&server, "engine-guest").await;

        assert!(text.contains("isn't in a room guests can use"), "{text}");
    }

    #[tokio::test]
    async fn an_invited_guests_turn_is_held_to_their_own_devices() {
        let (profiles, ids) = household_of(&["Jerry", "Ada"]).await;
        profiles.set_role(&ids[1], Role::Guest, None).await.unwrap();
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = lamp_server(Arc::new(OneLightInKitchen), profiles, turns.clone());
        let _lease = turn_as(&turns, "engine-ada", ProfileScope::Owner(ids[1].clone()));

        let text = lamp_on_from(&server, "engine-ada").await;

        assert!(text.contains("Ask Jerry."), "{text}");
    }

    #[tokio::test]
    async fn a_scheduled_run_switches_a_device_though_nobody_is_present() {
        let (profiles, _) = household_of(&["Jerry", "Liz"]).await;
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = lamp_server(Arc::new(OneLightInKitchen), profiles, turns.clone());
        let _lease = turn_as(&turns, "sched-lights-1794700000", ProfileScope::Guest);

        let text = lamp_on_from(&server, "sched-lights-1794700000").await;

        assert!(text.contains("power=on"), "{text}");
    }

    #[tokio::test]
    async fn a_members_turn_uses_any_device() {
        let (profiles, ids) = household_of(&["Jerry", "Liz"]).await;
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = lamp_server(Arc::new(OneLightInKitchen), profiles, turns.clone());
        let _lease = turn_as(&turns, "engine-liz", ProfileScope::Owner(ids[1].clone()));

        let text = lamp_on_from(&server, "engine-liz").await;

        assert!(text.contains("power=on"), "{text}");
    }

    #[tokio::test]
    async fn a_member_whose_profile_cannot_be_read_is_held_as_a_guest() {
        let (profiles, _) = household_of(&["Jerry", "Liz"]).await;
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = lamp_server(Arc::new(OneLightInKitchen), profiles, turns.clone());
        let _lease = turn_as(&turns, "engine-gone", ProfileScope::Owner("gone".into()));

        let text = lamp_on_from(&server, "engine-gone").await;

        assert!(!text.contains("power=on"), "{text}");
    }

    #[tokio::test]
    async fn a_call_no_turn_resolves_is_a_guests_where_the_household_has_several() {
        let (profiles, _) = household_of(&["Jerry", "Liz"]).await;
        let server = lamp_server(
            Arc::new(OneLightInKitchen),
            profiles,
            Arc::new(TurnAuthorityRegistry::new()),
        );

        let text = lamp_on_from(&server, "engine-nobody").await;

        assert!(text.contains("isn't in a room guests can use"), "{text}");
    }

    #[tokio::test]
    async fn a_call_no_turn_resolves_is_the_households_where_it_has_one_member() {
        let (profiles, _) = household_of(&["Jerry"]).await;
        let server = lamp_server(
            Arc::new(OneLightInKitchen),
            profiles,
            Arc::new(TurnAuthorityRegistry::new()),
        );

        let text = lamp_on_from(&server, "engine-nobody").await;

        assert!(text.contains("power=on"), "{text}");
    }

    struct RegistryDown;
    #[async_trait]
    impl DeviceRegistry for RegistryDown {
        async fn register(
            &self,
            _: pond_core::user_data::ports::device_registry::RegisterDeviceRequest,
        ) -> anyhow::Result<Device> {
            anyhow::bail!("down")
        }
        async fn list_devices(&self) -> anyhow::Result<Vec<Device>> {
            anyhow::bail!("down")
        }
        async fn get_device(&self, _: &str) -> anyhow::Result<Option<Device>> {
            anyhow::bail!("down")
        }
        async fn unregister(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("down")
        }
        async fn heartbeat(&self, _: &str) -> anyhow::Result<()> {
            anyhow::bail!("down")
        }
    }

    #[tokio::test]
    async fn a_guest_is_not_let_through_when_the_device_list_is_down() {
        let (profiles, _) = household_of(&["Jerry", "Liz"]).await;
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = lamp_server(Arc::new(RegistryDown), profiles, turns.clone());
        let _lease = turn_as(&turns, "engine-guest", ProfileScope::Guest);

        let text = lamp_on_from(&server, "engine-guest").await;

        assert_eq!(text, DEVICES_UNCHECKED);
    }

    /// Builds a server with no guest restrictions in force, for tests that aren't about
    /// guest scoping at all.
    fn unrestricted_server(
        control: Arc<dyn DeviceControlPort + Send + Sync>,
        registry: Arc<dyn DeviceRegistry + Send + Sync>,
    ) -> DeviceControlMcpServer {
        DeviceControlMcpServer::new(
            control,
            registry,
            Arc::new(pond_core::user_data::mocks::mock_guest_room_access::MockGuestRoomAccess),
            Arc::new(pond_core::user_data::mocks::mock_guest_device_access::MockGuestDeviceAccess),
            Arc::new(pond_core::user_data::mocks::mock_profile::MockProfileRepository::new()),
        )
    }

    #[tokio::test]
    async fn an_unidentified_callers_command_still_runs_but_is_not_remembered() {
        use pond_core::user_data::mocks::mock_device_control::RecordingDeviceControl;
        use pond_core::user_data::mocks::mock_last_action::MockLastActionRepository;

        let control = Arc::new(RecordingDeviceControl::default());
        let last_action = Arc::new(MockLastActionRepository::default());
        let server = unrestricted_server(
            control.clone(),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        )
        .with_last_action(last_action.clone())
        .with_registries(
            Arc::new(TurnAuthorityRegistry::new()),
            Arc::new(ChildSessionRegistry::new()),
        );

        // No turn published for this session: nobody resolves.
        let result = server
            .run_set_device_state(
                &meta_for("engine-nobody"),
                &ProfileScope::Household,
                None,
                &UnlockCaller::Unattended,
                SetDeviceStateParams {
                    device_id: "lamp-1".into(),
                    power: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        assert!(
            format!("{:?}", result.content).contains("power=on"),
            "the command still ran"
        );
        assert_eq!(
            control.last_call().as_deref(),
            Some("set_power(lamp-1, on=true)")
        );
        assert!(last_action.last_for("amina").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn without_last_action_wired_the_command_runs_unaffected() {
        let server = unrestricted_server(
            Arc::new(StubControl),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        );

        let result = server
            .run_set_device_state(
                &meta_for("engine-amina"),
                &ProfileScope::Household,
                None,
                &UnlockCaller::Unattended,
                SetDeviceStateParams {
                    device_id: "lamp-1".into(),
                    power: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(format!("{:?}", result.content).contains("power=on"));
    }

    // ── Undoing a remembered command ──────────────────────────────────────────

    #[tokio::test]
    async fn undo_restores_the_before_state_and_forgets_it() {
        use pond_core::user_data::domain::profile::ProfileScope;
        use pond_core::user_data::mocks::mock_device_control::RecordingDeviceControl;
        use pond_core::user_data::mocks::mock_last_action::MockLastActionRepository;

        let control = Arc::new(RecordingDeviceControl::default());
        control.set_power("lamp-1", false).await.unwrap(); // the state before the command under test

        let last_action = Arc::new(MockLastActionRepository::default());
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let children = Arc::new(ChildSessionRegistry::new());
        let server = unrestricted_server(
            control.clone(),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        )
        .with_last_action(last_action.clone())
        .with_registries(turns.clone(), children);

        let _lease = turn_as(&turns, "engine-amina", ProfileScope::Owner("amina".into()));
        server
            .run_set_device_state(
                &meta_for("engine-amina"),
                &ProfileScope::Household,
                None,
                &UnlockCaller::Unattended,
                SetDeviceStateParams {
                    device_id: "lamp-1".into(),
                    power: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(last_action.last_for("amina").await.unwrap().is_some());

        let result = server
            .run_undo_last_action(&meta_for("engine-amina"))
            .await
            .unwrap();

        assert!(
            format!("{:?}", result.content).contains("power=off"),
            "{:?}",
            result.content
        );
        assert_eq!(
            control.last_call().as_deref(),
            Some("set_power(lamp-1, on=false)")
        );
        assert!(
            last_action.last_for("amina").await.unwrap().is_none(),
            "a fully reversed action should be forgotten"
        );
    }

    #[tokio::test]
    async fn undoing_with_nothing_recorded_says_so() {
        use pond_core::user_data::domain::profile::ProfileScope;
        use pond_core::user_data::mocks::mock_last_action::MockLastActionRepository;

        let last_action = Arc::new(MockLastActionRepository::default());
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = unrestricted_server(
            Arc::new(StubControl),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        )
        .with_last_action(last_action)
        .with_registries(turns.clone(), Arc::new(ChildSessionRegistry::new()));

        let _lease = turn_as(&turns, "engine-amina", ProfileScope::Owner("amina".into()));
        let result = server
            .run_undo_last_action(&meta_for("engine-amina"))
            .await
            .unwrap();

        assert!(format!("{:?}", result.content).contains("nothing to undo"));
    }

    #[tokio::test]
    async fn undoing_for_an_unidentified_caller_says_so() {
        use pond_core::user_data::mocks::mock_last_action::MockLastActionRepository;

        let server = unrestricted_server(
            Arc::new(StubControl),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        )
        .with_last_action(Arc::new(MockLastActionRepository::default()))
        .with_registries(
            Arc::new(TurnAuthorityRegistry::new()),
            Arc::new(ChildSessionRegistry::new()),
        );

        // No turn published for this session: nobody resolves.
        let result = server
            .run_undo_last_action(&meta_for("engine-nobody"))
            .await
            .unwrap();

        assert!(format!("{:?}", result.content).contains("can't tell who's asking"));
    }

    /// Records every lock and unlock it is asked for, so a test can say a door was never told
    /// to unlock.
    #[derive(Default)]
    struct LockRecorder {
        state: Mutex<DeviceStatePatch>,
        locks: Mutex<Vec<bool>>,
    }
    impl LockRecorder {
        fn unlocks(&self) -> usize {
            self.locks
                .lock()
                .unwrap()
                .iter()
                .filter(|locked| !**locked)
                .count()
        }
        fn seed(&self, on: bool, locked: bool) {
            let mut s = self.state.lock().unwrap();
            s.on = Some(on);
            s.locked = Some(locked);
        }
    }
    #[async_trait]
    impl DeviceControlPort for LockRecorder {
        async fn set_power(&self, id: &str, on: bool) -> anyhow::Result<DeviceControlOutcome> {
            self.state.lock().unwrap().on = Some(on);
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    on: Some(on),
                    ..Default::default()
                },
            ))
        }
        async fn set_brightness(
            &self,
            id: &str,
            percent: u8,
        ) -> anyhow::Result<DeviceControlOutcome> {
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    brightness: Some(percent),
                    ..Default::default()
                },
            ))
        }
        async fn set_target_temp(
            &self,
            id: &str,
            celsius: f32,
        ) -> anyhow::Result<DeviceControlOutcome> {
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    target_temp: Some(celsius),
                    ..Default::default()
                },
            ))
        }
        async fn set_locked(&self, id: &str, locked: bool) -> anyhow::Result<DeviceControlOutcome> {
            self.locks.lock().unwrap().push(locked);
            self.state.lock().unwrap().locked = Some(locked);
            Ok(DeviceControlOutcome::new(
                id,
                DeviceStatePatch {
                    locked: Some(locked),
                    ..Default::default()
                },
            ))
        }
        async fn state_patch(&self, _id: &str) -> anyhow::Result<DeviceStatePatch> {
            Ok(self.state.lock().unwrap().clone())
        }
    }

    #[tokio::test]
    async fn an_undo_that_would_unlock_a_door_leaves_it_locked_and_keeps_the_record() {
        use pond_core::user_data::domain::profile::ProfileScope;
        use pond_core::user_data::mocks::mock_last_action::MockLastActionRepository;

        let control = Arc::new(LockRecorder::default());
        control.seed(false, false); // lamp off, door unlocked, before the command under test

        let last_action = Arc::new(MockLastActionRepository::default());
        let turns = Arc::new(TurnAuthorityRegistry::new());
        let server = unrestricted_server(
            control.clone(),
            Arc::new(OneDevice(device("lamp-1", "Lamp", "light"))),
        )
        .with_last_action(last_action.clone())
        .with_registries(turns.clone(), Arc::new(ChildSessionRegistry::new()));

        let _lease = turn_as(&turns, "engine-amina", ProfileScope::Owner("amina".into()));
        server
            .run_set_device_state(
                &meta_for("engine-amina"),
                &ProfileScope::Household,
                None,
                &UnlockCaller::Unattended,
                SetDeviceStateParams {
                    device_id: "lamp-1".into(),
                    power: Some(true),
                    locked: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let recorded_before_undo = last_action.last_for("amina").await.unwrap().unwrap();

        let result = server
            .run_undo_last_action(&meta_for("engine-amina"))
            .await
            .unwrap();

        let text = format!("{:?}", result.content);
        assert!(text.contains("power=off"), "{text}"); // this half of the undo went through
        assert!(text.contains("never unlocks"), "{text}"); // this half did not
        assert_eq!(
            control.unlocks(),
            0,
            "undo must never tell a door to unlock"
        );

        assert_eq!(
            last_action.last_for("amina").await.unwrap(),
            Some(recorded_before_undo),
            "a partly failed undo must not forget the action -- there's still something to retry"
        );
    }

    fn door_server(control: Arc<LockRecorder>) -> DeviceControlMcpServer {
        unrestricted_server(
            control,
            Arc::new(OneDevice(device("door-1", "Front door", "lock"))),
        )
    }

    fn unlock_door() -> SetDeviceStateParams {
        SetDeviceStateParams {
            device_id: "door-1".into(),
            locked: Some(false),
            ..Default::default()
        }
    }

    fn turn(session: &str, turn: u64) -> UnlockCaller {
        UnlockCaller::Turn {
            session: session.into(),
            turn,
        }
    }

    #[tokio::test]
    async fn a_conversation_unlocks_a_door_only_after_the_person_answers() {
        use pond_core::user_data::domain::profile::ProfileScope;
        let control = Arc::new(LockRecorder::default());
        let server = door_server(control.clone());
        let meta = RequestMetaObject::new();
        let ask = |caller: UnlockCaller| {
            let server = server.clone();
            let meta = meta.clone();
            async move {
                let result = server
                    .run_set_device_state(
                        &meta,
                        &ProfileScope::Household,
                        None,
                        &caller,
                        unlock_door(),
                    )
                    .await
                    .unwrap();
                format!("{:?}", result.content)
            }
        };

        let first = ask(turn("unlock-test-answer", 1)).await;
        assert!(first.contains("needs the person's go-ahead"), "{first}");
        let again = ask(turn("unlock-test-answer", 1)).await;
        assert!(again.contains("new message"), "{again}");
        assert_eq!(
            control.unlocks(),
            0,
            "nothing unlocks before the person answers"
        );

        let answered = ask(turn("unlock-test-answer", 2)).await;
        assert!(answered.contains("locked=false"), "{answered}");
        assert_eq!(control.unlocks(), 1);
    }

    #[tokio::test]
    async fn nobody_present_never_unlocks_a_door_but_may_lock_it() {
        use pond_core::user_data::domain::profile::ProfileScope;
        let control = Arc::new(LockRecorder::default());
        let server = door_server(control.clone());
        let meta = RequestMetaObject::new();
        for _ in 0..2 {
            let refused = server
                .run_set_device_state(
                    &meta,
                    &ProfileScope::Household,
                    None,
                    &UnlockCaller::Unattended,
                    unlock_door(),
                )
                .await
                .unwrap();
            let text = format!("{:?}", refused.content);
            assert!(text.contains("cannot unlock a door"), "{text}");
        }
        assert_eq!(control.unlocks(), 0);

        server
            .run_set_device_state(
                &meta,
                &ProfileScope::Household,
                None,
                &UnlockCaller::Unattended,
                SetDeviceStateParams {
                    device_id: "door-1".into(),
                    locked: Some(true),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            *control.locks.lock().unwrap(),
            vec![true],
            "locking needs no go-ahead"
        );
    }
}
