//! Driven port: requests that a paired device become a household member's
//! ([`crate::user_data::domain::device_link`]).

use anyhow::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::user_data::domain::device_link::DeviceLinkRequest;

/// The link requests a pond keeps. A device has at most one open request: asking again replaces it.
#[async_trait]
pub trait DeviceLinkRequests: Send + Sync {
    /// Store `request`, closing any request the same device still has open.
    async fn open(&self, request: &DeviceLinkRequest) -> Result<()>;

    /// Requests still open at `now`, oldest first.
    async fn open_requests(&self, now: DateTime<Utc>) -> Result<Vec<DeviceLinkRequest>>;

    /// The request with this id while it is open at `now`; `None` once answered or expired.
    async fn open_request(&self, id: &str, now: DateTime<Utc>)
        -> Result<Option<DeviceLinkRequest>>;

    /// Record the answer from `by_device`. `Ok(false)` when it was no longer open, so two answers
    /// racing cannot both take effect.
    async fn close(
        &self,
        id: &str,
        approved: bool,
        by_device: &str,
        now: DateTime<Utc>,
    ) -> Result<bool>;
}
