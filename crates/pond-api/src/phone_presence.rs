//! Knowing a member is home from their own phone (`pond_core::user_data::domain::phone_presence`).
//!
//! `GET /presence/phone` tells the calling phone whether it is linked and whether it counts as
//! home; `POST /presence/phone {device_name}` links it to the paired Bluetooth device of that name;
//! `DELETE /presence/phone` unlinks it. Only the phone itself can do either: the caller is the
//! device its token was issued to, and the member is the one that device belongs to.
//!
//! [`spawn`] asks every linked phone for its name each minute (`hcitool name`, a remote name
//! request: no connection, no audio taken) and publishes `BusEvent::Presence` on each change, with
//! `IdentificationSource::PairedDevice`, since the evidence is a device paired to that member.

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::{
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::Utc;
use pond_core::security::ports::policy::Principal;
use pond_core::shared::domain::session_activity::{PresenceTransition, ProfilePresence};
use pond_core::shared::ports::event_bus::{BusEvent, EventBus};
use pond_core::user_data::domain::phone_presence::{
    match_bluetooth_name, NameMatch, PhoneLink, PresenceTracker, PROBE_EVERY_SECS,
};
use pond_core::user_data::domain::session::IdentificationSource;
use pond_core::user_data::ports::device_attribution::DeviceAttribution;
use pond_core::user_data::ports::phone_presence::PhoneLinks;
use serde::Deserialize;
use serde_json::json;
use sqlx::{Pool, Sqlite};

use crate::AppState;

/// One remote name request; a phone out of range answers nothing, and the page times out sooner.
const NAME_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// What the pond believes about each linked phone, shared by the probe loop and the status route.
static TRACKER: LazyLock<Mutex<PresenceTracker>> =
    LazyLock::new(|| Mutex::new(PresenceTracker::new()));

fn tracker() -> std::sync::MutexGuard<'static, PresenceTracker> {
    TRACKER.lock().unwrap_or_else(|e| e.into_inner())
}

fn refuse(status: StatusCode, code: &str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

fn failed(what: &'static str, error: anyhow::Error) -> Response {
    tracing::warn!(kind = "phone_presence_failed", %error, what, "a phone presence request failed");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "phone_presence_unavailable",
    )
}

fn links(pool: &Pool<Sqlite>) -> pond_infra::sqlite_phone_presence::SqlitePhoneLinks {
    pond_infra::sqlite_phone_presence::SqlitePhoneLinks::new(pool.clone())
}

/// The calling phone and the member it belongs to. A caller with no token, or a device that is
/// nobody's, cannot say whose presence this would be.
async fn caller(
    state: &AppState,
    principal: Option<&Extension<Principal>>,
) -> Result<(String, String), Response> {
    let device_id = principal
        .and_then(|Extension(p)| p.device_id.clone())
        .ok_or_else(|| refuse(StatusCode::FORBIDDEN, "not_a_paired_device"))?;
    let attribution = pond_infra::sqlite_device_attribution::SqliteDeviceAttribution::new(
        state.db.system.clone(),
    );
    match attribution.device_profile(&device_id).await {
        Ok(Some(profile_id)) => Ok((device_id, profile_id)),
        Ok(None) => Err(refuse(StatusCode::CONFLICT, "device_has_no_member")),
        Err(error) => Err(failed("device_profile", error)),
    }
}

fn status_body(link: Option<&PhoneLink>) -> serde_json::Value {
    match link {
        None => json!({ "linked": false }),
        Some(link) => {
            let (home, last_seen) = tracker().status(&link.device_id);
            json!({
                "linked": true,
                "bluetooth_name": link.bluetooth_name,
                "bluetooth_address": link.bluetooth_address,
                "home": home,
                "last_seen": last_seen,
                "linked_at": link.linked_at,
            })
        }
    }
}

/// `GET /presence/phone`: whether this phone is linked, and whether it counts as home now.
pub async fn phone_status(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let (device_id, _) = match caller(&state, principal.as_ref()).await {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    match links(&state.db.system).link_for(&device_id).await {
        Ok(link) => Json(status_body(link.as_ref())).into_response(),
        Err(error) => failed("link_for", error),
    }
}

#[derive(Deserialize)]
pub struct LinkBody {
    /// The phone's own name, which its Bluetooth name usually is.
    device_name: String,
}

/// `(address, name)` from a `bluetoothctl paired-devices` or `devices Paired` answer.
pub fn parse_paired_named(list: &str) -> Vec<(String, String)> {
    list.lines()
        .filter_map(|line| line.strip_prefix("Device "))
        .filter_map(|rest| {
            let (address, name) = rest.split_once(' ')?;
            Some((
                crate::connections::valid_mac(address)?,
                name.trim().to_string(),
            ))
        })
        .collect()
}

/// `POST /presence/phone`: link this phone to the paired Bluetooth device with its name.
pub async fn link_phone(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
    Json(body): Json<LinkBody>,
) -> Response {
    let (device_id, profile_id) = match caller(&state, principal.as_ref()).await {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    let Some(list) = crate::bluetooth_keeper::paired_devices().await else {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "bluetooth_unavailable");
    };
    let paired = parse_paired_named(&list);
    let address = match match_bluetooth_name(&body.device_name, &paired) {
        Ok(address) => address,
        Err(refusal) => {
            tracing::info!(
                kind = "phone_presence_unmatched",
                device_id,
                device_name = %body.device_name,
                paired = paired.len(),
                code = refusal.code(),
                "a phone asked to be linked, and no single paired device has its name"
            );
            return refuse(StatusCode::CONFLICT, refusal.code());
        }
    };
    let link = PhoneLink {
        device_id: device_id.clone(),
        profile_id,
        bluetooth_address: address,
        bluetooth_name: body.device_name.trim().to_string(),
        linked_at: Utc::now(),
    };
    let store = links(&state.db.system);
    match store.may_be_another_members(&link).await {
        Ok(false) => {}
        Ok(true) => {
            tracing::warn!(
                kind = "phone_presence_refused",
                device_id,
                address = %link.bluetooth_address,
                "a phone asked to be linked to a Bluetooth device that may be another member's"
            );
            // Not a code of its own: it would tell the caller that the other member linked theirs.
            return refuse(StatusCode::CONFLICT, NameMatch::Ambiguous.code());
        }
        Err(error) => return failed("may_be_another_members", error),
    }
    if let Err(error) = store.link(&link).await {
        return failed("link", error);
    }
    tracing::info!(
        kind = "phone_presence_linked",
        device_id,
        profile_id = %link.profile_id,
        address = %link.bluetooth_address,
        "a member's phone is linked; the pond will know when they are home"
    );
    Json(status_body(Some(&link))).into_response()
}

/// `DELETE /presence/phone`: stop using this phone to know its member is home.
pub async fn unlink_phone(
    State(state): State<Arc<AppState>>,
    principal: Option<Extension<Principal>>,
) -> Response {
    let (device_id, profile_id) = match caller(&state, principal.as_ref()).await {
        Ok(caller) => caller,
        Err(refusal) => return refusal,
    };
    match links(&state.db.system).unlink(&device_id).await {
        Ok(was_linked) => {
            tracing::info!(
                kind = "phone_presence_unlinked",
                device_id,
                profile_id,
                was_linked,
                "a member's phone is no longer used for presence"
            );
            Json(json!({ "linked": false })).into_response()
        }
        Err(error) => failed("unlink", error),
    }
}

/// Whether the phone at `address` answered a remote name request. Never connects.
async fn answers(address: &str) -> bool {
    let request = tokio::process::Command::new("hcitool")
        .args(["name", address])
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(NAME_REQUEST_TIMEOUT, request).await {
        Ok(Ok(out)) => {
            out.status.success() && !String::from_utf8_lossy(&out.stdout).trim().is_empty()
        }
        Ok(Err(error)) => {
            tracing::debug!(%error, "hcitool could not run");
            false
        }
        Err(_) => false,
    }
}

fn publish(
    bus: &Arc<dyn EventBus>,
    profile_id: &str,
    device_id: &str,
    transition: PresenceTransition,
) {
    tracing::info!(
        kind = "phone_presence_edge",
        profile_id,
        device_id,
        transition = transition.as_str(),
        "what a member's phone says about where they are changed"
    );
    bus.publish(BusEvent::Presence(ProfilePresence {
        profile_id: profile_id.to_string(),
        transition,
        source: IdentificationSource::PairedDevice,
        confidence: None,
        session_id: format!("phone:{device_id}"),
        at: Utc::now(),
    }));
}

/// Starts the probe loop. Stops, with a warning, where `hcitool` is missing.
pub fn spawn(pool: Pool<Sqlite>, bus: Arc<dyn EventBus>) {
    tokio::spawn(async move {
        if tokio::process::Command::new("hcitool")
            .arg("dev")
            .output()
            .await
            .is_err()
        {
            tracing::warn!(
                kind = "phone_presence_unavailable",
                "hcitool is not installed; the pond cannot tell from members' phones who is home"
            );
            return;
        }
        tracing::info!(
            kind = "phone_presence_started",
            every_secs = PROBE_EVERY_SECS,
            "asking members' linked phones whether they are home"
        );
        let store = links(&pool);
        let mut interval = tokio::time::interval(Duration::from_secs(PROBE_EVERY_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let linked = match store.links().await {
                Ok(linked) => linked,
                Err(error) => {
                    tracing::warn!(kind = "phone_presence_failed", %error, "could not read the linked phones");
                    continue;
                }
            };
            let dropped = tracker().keep_only(&linked);
            for (device_id, profile_id) in dropped {
                publish(&bus, &profile_id, &device_id, PresenceTransition::Unknown);
            }
            for link in linked {
                let answered = answers(&link.bluetooth_address).await;
                let change = tracker().observe(&link, answered, Utc::now());
                tracing::debug!(device_id = %link.device_id, answered, "asked a linked phone");
                if let Some(transition) = change {
                    publish(&bus, &link.profile_id, &link.device_id, transition);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_paired_list_yields_addresses_with_their_names() {
        let list =
            "Device 70:4E:E0:F4:2E:EC Emmanuel's A57\nDevice 0F:A1:83:99:64:30 Beat Pro\nnoise\n";
        assert_eq!(
            parse_paired_named(list),
            [
                (
                    "70:4E:E0:F4:2E:EC".to_string(),
                    "Emmanuel's A57".to_string()
                ),
                ("0F:A1:83:99:64:30".to_string(), "Beat Pro".to_string()),
            ]
        );
    }

    #[test]
    fn a_status_without_a_link_says_so_and_nothing_else() {
        assert_eq!(status_body(None), json!({ "linked": false }));
    }
}
