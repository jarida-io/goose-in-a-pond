//! The light ring (`docs/architecture/pond-light-ring.md`), fed by wrapping the ports setup already
//! goes through: the BLE peripheral says when a phone can find the pond, the Wi-Fi station when
//! it joins, and the code announcer which code is being read aloud. With no ring configured
//! nothing is wrapped.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use pond_adapters_light_ring::RingConfig;
use pond_connect::ble::{Advertisement, BleError, BlePeripheral, PeripheralStatus};
use pond_connect::setup_channel::SetupChannel;
use pond_core::network::domain::wifi::{
    CurrentNetwork, JoinedNetwork, NetworkStatus, WifiCapabilities, WifiForgetError, WifiJoinError,
    WifiNetwork, WifiPassphrase, WifiScanError,
};
use pond_core::network::ports::code_announcer::CodeAnnouncer;
use pond_core::network::ports::wifi_station::WifiStation;
use pond_core::network::services::light_ring::LightRingStatus;

/// The configured ring, or `None` when there is none or it cannot be opened; the pond runs either way.
pub fn from_env() -> Option<Arc<LightRingStatus>> {
    let config = match RingConfig::from_env() {
        Ok(Some(config)) => config,
        Ok(None) => return None,
        Err(error) => {
            tracing::warn!(kind = "light_ring_unavailable", %error, "light ring setting ignored");
            return None;
        }
    };
    match pond_adapters_light_ring::open(&config) {
        Ok(ring) => {
            tracing::info!(
                kind = "light_ring_started",
                ring = ?config.kind,
                leds = config.leds,
                "light ring ready"
            );
            Some(LightRingStatus::new(ring))
        }
        Err(error) => {
            tracing::warn!(
                kind = "light_ring_unavailable",
                ring = ?config.kind,
                %error,
                "the light ring could not be opened; the pond carries on without it"
            );
            None
        }
    }
}

pub struct RingPeripheral {
    inner: Arc<dyn BlePeripheral>,
    ring: Arc<LightRingStatus>,
}

impl RingPeripheral {
    pub fn wrap(
        inner: Arc<dyn BlePeripheral>,
        ring: Option<&Arc<LightRingStatus>>,
    ) -> Arc<dyn BlePeripheral> {
        match ring {
            Some(ring) => Arc::new(Self {
                inner,
                ring: ring.clone(),
            }),
            None => inner,
        }
    }
}

#[async_trait]
impl BlePeripheral for RingPeripheral {
    async fn start(&self, channel: Arc<SetupChannel>) -> Result<(), BleError> {
        self.inner.start(channel).await
    }

    async fn advertise(&self, advertisement: Option<Advertisement>) -> Result<(), BleError> {
        let open = advertisement.is_some();
        self.inner.advertise(advertisement).await?;
        self.ring.setup_open(open);
        Ok(())
    }

    async fn shutdown(&self) {
        self.inner.shutdown().await
    }

    fn status(&self) -> PeripheralStatus {
        self.inner.status()
    }
}

pub struct RingWifiStation {
    inner: Arc<dyn WifiStation>,
    ring: Arc<LightRingStatus>,
}

impl RingWifiStation {
    pub fn wrap(
        inner: Arc<dyn WifiStation>,
        ring: Option<&Arc<LightRingStatus>>,
    ) -> Arc<dyn WifiStation> {
        match ring {
            Some(ring) => Arc::new(Self {
                inner,
                ring: ring.clone(),
            }),
            None => inner,
        }
    }
}

#[async_trait]
impl WifiStation for RingWifiStation {
    async fn capabilities(&self) -> WifiCapabilities {
        self.inner.capabilities().await
    }

    async fn scan(&self) -> Result<Vec<WifiNetwork>, WifiScanError> {
        self.inner.scan().await
    }

    async fn join(
        &self,
        ssid: &str,
        passphrase: Option<&WifiPassphrase>,
        hidden: bool,
    ) -> Result<JoinedNetwork, WifiJoinError> {
        self.ring.joining_started();
        let joined = self.inner.join(ssid, passphrase, hidden).await;
        self.ring.joining_ended(joined.is_ok());
        joined
    }

    async fn status(&self) -> NetworkStatus {
        self.inner.status().await
    }

    async fn current(&self) -> Option<CurrentNetwork> {
        self.inner.current().await
    }

    async fn forget(&self, ssid: &str) -> Result<(), WifiForgetError> {
        self.inner.forget(ssid).await
    }
}

/// Shows the code while the speaker reads it. A pond with a ring and no working speaker still
/// offers spoken codes: whoever can see the ring is as present as whoever can hear it.
pub struct RingCodeAnnouncer {
    inner: Arc<dyn CodeAnnouncer>,
    ring: Arc<LightRingStatus>,
}

impl RingCodeAnnouncer {
    pub fn wrap(
        inner: Arc<dyn CodeAnnouncer>,
        ring: Option<&Arc<LightRingStatus>>,
    ) -> Arc<dyn CodeAnnouncer> {
        match ring {
            Some(ring) => Arc::new(Self {
                inner,
                ring: ring.clone(),
            }),
            None => inner,
        }
    }
}

#[async_trait]
impl CodeAnnouncer for RingCodeAnnouncer {
    async fn announce_code(&self, digits: &str) -> Result<()> {
        self.ring.show_code(digits);
        if let Err(error) = self.inner.announce_code(digits).await {
            tracing::warn!(
                kind = "spoken_code_failed",
                %error,
                "the pairing code could not be read aloud; it is on the light ring"
            );
        }
        Ok(())
    }

    async fn is_available(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use pond_core::network::domain::light_ring::RingState;
    use pond_core::network::mocks::mock_code_announcer::MockCodeAnnouncer;
    use pond_core::network::mocks::mock_wifi_station::MockWifiStation;
    use pond_core::network::ports::light_ring::LightRing;

    use super::*;

    #[derive(Default)]
    struct Recording(Mutex<Vec<RingState>>);

    impl LightRing for Recording {
        fn show(&self, state: RingState) {
            self.0.lock().unwrap().push(state);
        }
    }

    fn ring() -> (Arc<Recording>, Arc<LightRingStatus>) {
        let ring = Arc::new(Recording::default());
        (ring.clone(), LightRingStatus::new(ring))
    }

    #[tokio::test]
    async fn without_a_ring_nothing_is_wrapped() {
        let speaker: Arc<dyn CodeAnnouncer> = Arc::new(MockCodeAnnouncer::new());
        assert!(Arc::ptr_eq(
            &RingCodeAnnouncer::wrap(speaker.clone(), None),
            &speaker
        ));
    }

    #[tokio::test]
    async fn the_code_shows_even_when_the_speaker_fails() {
        let (shown, ring) = ring();
        let speaker = Arc::new(MockCodeAnnouncer::new());
        speaker.set_failing(true);
        speaker.set_unavailable(true);
        let announcer = RingCodeAnnouncer::wrap(speaker, Some(&ring));
        assert!(announcer.is_available().await);
        announcer.announce_code("482913").await.unwrap();
        assert_eq!(
            *shown.0.lock().unwrap(),
            vec![RingState::PairingCode {
                digits: "482913".into()
            }]
        );
    }

    #[tokio::test]
    async fn a_join_spins_then_turns_solid() {
        let (shown, ring) = ring();
        let station = RingWifiStation::wrap(Arc::new(MockWifiStation::new()), Some(&ring));
        let _ = station.join("Home", None, false).await;
        let shown = shown.0.lock().unwrap();
        assert_eq!(shown[0], RingState::JoiningWifi);
        assert!(matches!(shown[1], RingState::Ready | RingState::Off));
    }
}
