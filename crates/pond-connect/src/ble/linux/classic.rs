//! The classic Bluetooth listener: an RFCOMM profile registered with bluetoothd, whose accepted
//! streams run the same sessions as BLE. bluetoothd requires a bonded phone before it connects one.

use std::sync::Arc;

use bluer::rfcomm::{ConnectRequest, Profile, ProfileHandle, ReqError, Role};
use bluer::{Session, Uuid};
use futures::StreamExt;
use tokio::task::{JoinHandle, JoinSet};

use crate::classic::{serve, CLASSIC_SERVICE_UUID};
use crate::setup_channel::SetupChannel;

/// The registered profile and the session it runs; dropping it ends both.
pub(super) struct ClassicListener {
    task: JoinHandle<()>,
}

impl Drop for ClassicListener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl ClassicListener {
    pub(super) async fn start(
        session: &Session,
        channel: Arc<SetupChannel>,
    ) -> bluer::Result<Self> {
        let profile = session.register_profile(profile()).await?;
        tracing::info!(
            kind = "classic_serving",
            "the setup channel is served over classic Bluetooth to bonded phones"
        );
        Ok(Self {
            task: tokio::spawn(listen(profile, channel)),
        })
    }
}

fn profile() -> Profile {
    Profile {
        uuid: Uuid::from_u128(CLASSIC_SERVICE_UUID),
        name: Some("Pond setup".to_string()),
        role: Some(Role::Server),
        // 0 has bluetoothd pick a free channel. Left out, it registers the service and listens on
        // nothing, so a phone finds it and cannot connect.
        channel: Some(0),
        require_authentication: Some(true),
        // Authorization would ask an agent on a pond with no screen; the session itself refuses a
        // phone that cannot prove its pairing.
        require_authorization: Some(false),
        ..Default::default()
    }
}

async fn listen(mut profile: ProfileHandle, channel: Arc<SetupChannel>) {
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            request = profile.next() => match request {
                Some(request) => accept(request, &channel, &mut sessions),
                None => {
                    tracing::warn!(kind = "classic_stopped", "bluetoothd dropped the classic Bluetooth setup service");
                    return;
                }
            },
            Some(_) = sessions.join_next() => {}
        }
    }
}

fn accept(request: ConnectRequest, channel: &Arc<SetupChannel>, sessions: &mut JoinSet<()>) {
    if channel.is_session_open() || !channel.is_accepting() {
        tracing::info!(
            kind = "classic_refused",
            session_open = channel.is_session_open(),
            "refused a phone over classic Bluetooth"
        );
        request.reject(ReqError::Rejected);
        return;
    }
    let stream = match request.accept() {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(kind = "classic_accept_failed", %error, "could not take a phone's classic Bluetooth connection");
            return;
        }
    };
    tracing::info!(
        kind = "classic_connected",
        "a bonded phone connected over classic Bluetooth"
    );
    let channel = channel.clone();
    sessions.spawn(async move {
        match serve(&channel, stream).await {
            Ok(end) => tracing::info!(
                kind = "classic_ended",
                reason = end.map_or("link_closed", |end| end.as_str()),
                "the setup session over classic Bluetooth ended"
            ),
            Err(busy) => tracing::info!(kind = "classic_refused", %busy, "refused a phone over classic Bluetooth"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_profile_listens_and_takes_only_bonded_phones() {
        let profile = profile();
        assert_eq!(
            profile.channel,
            Some(0),
            "without a channel nothing listens"
        );
        assert_eq!(profile.require_authentication, Some(true));
        assert_eq!(profile.role, Some(Role::Server));
    }
}
