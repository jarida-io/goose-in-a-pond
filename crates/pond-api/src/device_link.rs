//! Linking a paired dashboard to a household member, approved on that member's own device
//! (`pond_core::user_data::domain::device_link`).
//!
//! `GET /devices/self/link` tells a dashboard whether it is waiting on a link and whom it may ask
//! (`GET /devices/self` already says whose it is); `POST /devices/self/link` asks to become a
//! member's; `GET /device-links` lists what the caller may answer; and
//! `POST /device-links/{id}/approve|decline` answers. A dashboard never links itself: the answer
//! must come from a device already attributed to that member, or to the main member.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::{DateTime, Utc};
use pond_core::mcp::ports::notification::{MemberDelivery, Notification, OpenScreen};
use pond_core::security::ports::policy::Principal;
use pond_core::user_data::domain::device_link::{
    dashboards_to_retire, may_answer, DashboardRow, DeviceLinkRequest,
};
use pond_core::user_data::domain::profile::Role;
use pond_core::user_data::ports::device_attribution::DeviceAttribution;
use pond_core::user_data::ports::device_link::DeviceLinkRequests;
use pond_core::user_data::ports::device_registry::DESKTOP_DEVICE_TYPE;
use serde::Deserialize;
use serde_json::json;

use crate::AppState;

fn refuse(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

fn failed(what: &'static str, error: anyhow::Error) -> Response {
    tracing::warn!(%error, what, "a device link request failed");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, "device_link_unavailable")
}

/// Built per request from the pool, as `routes::device_attribution` is.
fn links(state: &AppState) -> pond_infra::sqlite_device_link::SqliteDeviceLinkRequests {
    pond_infra::sqlite_device_link::SqliteDeviceLinkRequests::new(state.db.system.clone())
}

fn attribution(state: &AppState) -> pond_infra::sqlite_device_attribution::SqliteDeviceAttribution {
    pond_infra::sqlite_device_attribution::SqliteDeviceAttribution::new(state.db.system.clone())
}

/// The calling device, from its token alone; a caller with none (loopback bypass) has no device.
fn caller_device(principal: Option<&Extension<Principal>>) -> Result<String, Response> {
    principal
        .and_then(|Extension(p)| p.device_id.clone())
        .ok_or_else(|| refuse(StatusCode::FORBIDDEN, "not_a_paired_device"))
}

/// The household's members a device may be linked to: guests are not.
async fn linkable_members(state: &AppState) -> anyhow::Result<Vec<(String, String)>> {
    Ok(state
        .profile_repo
        .list()
        .await?
        .into_iter()
        .filter(|p| p.role != Role::Guest)
        .map(|p| (p.id, p.display_name))
        .collect())
}

/// `GET /devices/self/link`: whose this device is, any link it is waiting on, and, while it is
/// nobody's, the members it may ask to become.
pub async fn link_status(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let device_id = match caller_device(principal.as_ref()) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let device = match state.device_registry.get_device(&device_id).await {
        Ok(Some(device)) => device,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_device"),
        Err(error) => return failed("device", error),
    };
    let owner = match attribution(&state).device_profile(&device_id).await {
        Ok(owner) => owner,
        Err(error) => return failed("owner", error),
    };
    let members = match linkable_members(&state).await {
        Ok(members) => members,
        Err(error) => return failed("members", error),
    };
    let name_of = |id: &str| {
        members
            .iter()
            .find(|(member, _)| member == id)
            .map(|(_, name)| name.clone())
    };
    let pending = match links(&state).open_requests(Utc::now()).await {
        Ok(open) => open.into_iter().find(|r| r.device_id == device_id),
        Err(error) => return failed("pending", error),
    };
    Json(json!({
        "device_id": device_id,
        "name": device.name,
        "device_type": device.device_type,
        "linked_to": owner.as_deref().map(|id| json!({ "id": id, "name": name_of(id) })),
        "pending": pending.map(|r| json!({
            "request_id": r.id,
            "profile_id": r.profile_id,
            "name": name_of(&r.profile_id),
            "expires_at": r.expires_at,
        })),
        "members": if owner.is_none() {
            members.iter().map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>()
        } else {
            Vec::new()
        },
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct LinkBody {
    profile_id: String,
}

/// The member's notice: content-free on the wire like every notice, opening Devices on the phone.
fn link_notice(request: &DeviceLinkRequest) -> Notification {
    let mut fields = serde_json::Map::new();
    fields.insert("action".into(), json!("device_link"));
    fields.insert("request_id".into(), json!(request.id));
    // The member asked for this at the dashboard just now, and it lasts ten minutes: held for the
    // morning it would only ever lapse.
    fields.insert(
        pond_core::mcp::domain::notice_delivery::QUIET_PASS_KEY.into(),
        json!(true),
    );
    Notification {
        id: format!("device-link-{}", request.id),
        target: String::new(),
        category: "action_required".to_string(),
        title: "A dashboard asks to be yours".to_string(),
        body: format!(
            "{} wants to show your conversations. Approve it in Devices if it is you.",
            request.device_name
        ),
        timestamp: Utc::now().to_rfc3339(),
        data: Some(OpenScreen::Devices.merged_into(fields)),
    }
}

/// `POST /devices/self/link` `{"profile_id": "..."}`: a dashboard nobody owns asks to become that
/// member's. Only that member's phones are told; nothing changes until one of them approves.
pub async fn request_link(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Json(body): Json<LinkBody>,
) -> Response {
    let device_id = match caller_device(principal.as_ref()) {
        Ok(id) => id,
        Err(refusal) => return refusal,
    };
    let device = match state.device_registry.get_device(&device_id).await {
        Ok(Some(device)) => device,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_device"),
        Err(error) => return failed("device", error),
    };
    // A phone becomes a member's when it pairs; only a dashboard is linked afterwards.
    if device.device_type != DESKTOP_DEVICE_TYPE {
        return refuse(StatusCode::CONFLICT, "not_a_dashboard");
    }
    match attribution(&state).device_profile(&device_id).await {
        Ok(Some(_)) => return refuse(StatusCode::CONFLICT, "already_linked"),
        Ok(None) => {}
        Err(error) => return failed("owner", error),
    }
    match linkable_members(&state).await {
        Ok(members) if members.iter().any(|(id, _)| *id == body.profile_id) => {}
        Ok(_) => return refuse(StatusCode::BAD_REQUEST, "not_a_member"),
        Err(error) => return failed("members", error),
    }
    let request = DeviceLinkRequest::new(
        uuid::Uuid::new_v4().to_string(),
        device_id.clone(),
        device.name.clone(),
        body.profile_id.clone(),
        Utc::now(),
    );
    if let Err(error) = links(&state).open(&request).await {
        return failed("open", error);
    }
    let delivery = match &state.member_notifier {
        Some(notifier) => {
            notifier
                .notify_member(&request.profile_id, link_notice(&request))
                .await
        }
        None => MemberDelivery::Failed("no member notifier is wired".to_string()),
    };
    let delivered = matches!(delivery, MemberDelivery::Reached(_));
    tracing::info!(
        target: "giap::trace",
        kind = "device_link_requested",
        request = %request.id,
        device = %device_id,
        member = %request.profile_id,
        delivered,
        delivery = ?delivery,
        "a dashboard asked to become a member's"
    );
    Json(json!({
        "request_id": request.id,
        "expires_at": request.expires_at,
        "delivered": delivered,
    }))
    .into_response()
}

/// The calling device's member, and the main member, as `may_answer` takes them.
async fn answerer(
    state: &AppState,
    principal: Option<&Extension<Principal>>,
) -> Result<(String, Option<String>, Option<String>), Response> {
    let device_id = caller_device(principal)?;
    let caller = attribution(state)
        .device_profile(&device_id)
        .await
        .map_err(|error| failed("caller", error))?;
    let main = state
        .handshake
        .pairing_lock()
        .await
        .map_err(|error| failed("main member", error))?
        .owner_profile_id;
    Ok((device_id, caller, main))
}

/// `GET /device-links`: the open requests the caller may answer.
pub async fn requests(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let (_, caller, main) = match answerer(&state, principal.as_ref()).await {
        Ok(who) => who,
        Err(refusal) => return refusal,
    };
    match links(&state).open_requests(Utc::now()).await {
        Ok(open) => {
            let mine: Vec<_> = open
                .into_iter()
                .filter(|r| may_answer(&r.profile_id, caller.as_deref(), main.as_deref()))
                .collect();
            Json(json!({ "requests": mine })).into_response()
        }
        Err(error) => failed("requests", error),
    }
}

fn parsed_time(text: Option<&str>) -> Option<DateTime<Utc>> {
    text.and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc))
}

/// Retire the member's other dashboards unseen for a week: their sessions end and their rows go.
async fn retire_stale_dashboards(state: &AppState, linked: &str, member: &str) -> Vec<String> {
    let devices = match state.device_registry.list_devices().await {
        Ok(devices) => devices,
        Err(error) => {
            tracing::warn!(%error, "could not list devices; no old dashboard was retired");
            return Vec::new();
        }
    };
    let owners = attribution(state);
    let mut rows = Vec::new();
    for device in devices
        .iter()
        .filter(|d| d.device_type == DESKTOP_DEVICE_TYPE)
    {
        let profile_id = owners.device_profile(&device.id).await.ok().flatten();
        rows.push(DashboardRow {
            id: device.id.clone(),
            profile_id,
            last_seen: parsed_time(device.last_seen.as_deref()),
        });
    }
    let mut retired = Vec::new();
    for id in dashboards_to_retire(&rows, linked, member, Utc::now()) {
        let revoked = state.handshake.revoke_device(&id).await;
        let removed = state.device_registry.unregister(&id).await;
        match (&revoked, &removed) {
            (Ok(sessions), Ok(())) => {
                tracing::info!(
                    target: "giap::trace",
                    kind = "dashboard_retired",
                    device = %id,
                    member,
                    sessions = *sessions,
                    replaced_by = linked,
                    "a member's dashboard unseen for a week was retired"
                );
                retired.push(id);
            }
            _ => tracing::warn!(
                device = %id,
                revoked = ?revoked.as_ref().err(),
                removed = ?removed.as_ref().err(),
                "an old dashboard could not be retired"
            ),
        }
    }
    retired
}

async fn answer(
    state: Arc<AppState>,
    principal: Option<Extension<Principal>>,
    id: String,
    approve: bool,
) -> Response {
    let (device_id, caller, main) = match answerer(&state, principal.as_ref()).await {
        Ok(who) => who,
        Err(refusal) => return refusal,
    };
    let store = links(&state);
    let now = Utc::now();
    let request = match store.open_request(&id, now).await {
        Ok(Some(request)) => request,
        Ok(None) => return refuse(StatusCode::NOT_FOUND, "no_such_request"),
        Err(error) => return failed("request", error),
    };
    if !may_answer(&request.profile_id, caller.as_deref(), main.as_deref()) {
        return refuse(StatusCode::FORBIDDEN, "not_yours_to_answer");
    }
    match store.close(&id, approve, &device_id, now).await {
        Ok(true) => {}
        Ok(false) => return refuse(StatusCode::NOT_FOUND, "no_such_request"),
        Err(error) => return failed("close", error),
    }
    let mut retired = Vec::new();
    if approve {
        if let Err(error) = attribution(&state)
            .set_device_profile(&request.device_id, Some(&request.profile_id))
            .await
        {
            return failed("link", error);
        }
        retired = retire_stale_dashboards(&state, &request.device_id, &request.profile_id).await;
    }
    tracing::info!(
        target: "giap::trace",
        kind = "device_link_answered",
        request = %id,
        device = %request.device_id,
        member = %request.profile_id,
        approved = approve,
        answered_from = %device_id,
        retired = retired.len(),
        "a dashboard's link request was answered"
    );
    Json(json!({ "id": id, "approved": approve, "retired": retired })).into_response()
}

/// `POST /device-links/{id}/approve`
pub async fn approve(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Path(id): Path<String>,
) -> Response {
    answer(state, principal, id, true).await
}

/// `POST /device-links/{id}/decline`
pub async fn decline(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Path(id): Path<String>,
) -> Response {
    answer(state, principal, id, false).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use pond_core::mcp::domain::notice_delivery::passes_quiet_hours;

    #[test]
    fn a_link_request_reaches_the_member_in_quiet_hours() {
        let request = DeviceLinkRequest::new(
            "r1".into(),
            "pond-desktop-df03baaa".into(),
            "Pond dashboard".into(),
            "emmanuel".into(),
            Utc::now(),
        );
        let notice = link_notice(&request);
        assert!(
            passes_quiet_hours(&notice),
            "asked for just now and gone in ten minutes, it must not wait for the morning"
        );
        assert_eq!(notice.category, "action_required");
    }
}
