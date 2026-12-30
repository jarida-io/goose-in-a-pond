//! Driven port: the phones household members linked so the pond knows when they are home
//! ([`crate::user_data::domain::phone_presence`]).

use anyhow::Result;
use async_trait::async_trait;

use crate::user_data::domain::phone_presence::PhoneLink;

/// The linked phones a pond keeps, one per paired app device.
#[async_trait]
pub trait PhoneLinks: Send + Sync {
    /// Store `link`, replacing any link the same device had.
    async fn link(&self, link: &PhoneLink) -> Result<()>;

    /// Remove the device's link. `Ok(false)` when it had none.
    async fn unlink(&self, device_id: &str) -> Result<bool>;

    /// The device's link, if it has one.
    async fn link_for(&self, device_id: &str) -> Result<Option<PhoneLink>>;

    /// Whether the phone `link` names may be another member's: they linked its address, or their
    /// own paired device has its name.
    async fn may_be_another_members(&self, link: &PhoneLink) -> Result<bool>;

    /// Every link, oldest first.
    async fn links(&self) -> Result<Vec<PhoneLink>>;
}
