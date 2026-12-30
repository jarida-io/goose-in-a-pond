//! What every OS's peripheral offers the server. It only moves bytes: the GATT service carries
//! [`SetupChannel`] sessions, and the advertisement carries nothing but the card's id.

use std::sync::Arc;

use async_trait::async_trait;

use pond_core::network::domain::discriminator::Discriminator;

use crate::setup_channel::SetupChannel;

pub use pond_core::network::domain::peripheral::PeripheralStatus;

/// Exactly what a pond may advertise (spec: "Advertising"): its card's id in the service UUID,
/// and its name in the local name, and nothing else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advertisement {
    pub pond_id: Discriminator,
    /// The household's name for this pond (`home_name`), when it has one.
    pub name: Option<String>,
}

/// The name the pond is advertising under now, written by the advertising controller and read by
/// the status route, so what Settings shows is what phones see.
pub type ShownName = std::sync::Arc<std::sync::RwLock<String>>;

impl Advertisement {
    /// The advertisement of a pond with no name yet: its card's label.
    pub const fn card(pond_id: Discriminator) -> Self {
        Self {
            pond_id,
            name: None,
        }
    }

    /// In the advertising PDU, where every scan sees it.
    pub const fn service_uuid(&self) -> u128 {
        super::advertised_service_uuid(self.pond_id)
    }

    /// In the scan response, when the stack sends one, and the adapter's name phones pair with; a
    /// phone never depends on it to find the pond.
    pub fn local_name(&self) -> String {
        super::display_name(self.pond_id, self.name.as_deref())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BleError {
    #[error("bluetooth is unavailable here: {0}")]
    Unavailable(String),
    #[error("bluetooth failed: {0}")]
    Failed(String),
}

#[async_trait]
pub trait BlePeripheral: Send + Sync {
    /// Registers the GATT service; every connection it accepts is one `channel.open()` session.
    async fn start(&self, channel: Arc<SetupChannel>) -> Result<(), BleError>;

    /// `Some` advertises exactly this; `None` stops advertising. Neither touches an open session,
    /// which ends only when the phone disconnects or the session itself times out.
    async fn advertise(&self, advertisement: Option<Advertisement>) -> Result<(), BleError>;

    async fn shutdown(&self);

    fn status(&self) -> PeripheralStatus;
}
