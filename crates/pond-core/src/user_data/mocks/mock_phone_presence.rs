//! In-memory [`PhoneLinks`] for tests.

use std::sync::Mutex;

use anyhow::Result;
use async_trait::async_trait;

use crate::user_data::domain::phone_presence::PhoneLink;
use crate::user_data::ports::phone_presence::PhoneLinks;

#[derive(Default)]
pub struct MockPhoneLinks {
    links: Mutex<Vec<PhoneLink>>,
}

#[async_trait]
impl PhoneLinks for MockPhoneLinks {
    async fn link(&self, link: &PhoneLink) -> Result<()> {
        let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        links.retain(|l| l.device_id != link.device_id);
        links.push(link.clone());
        Ok(())
    }

    async fn unlink(&self, device_id: &str) -> Result<bool> {
        let mut links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        let before = links.len();
        links.retain(|l| l.device_id != device_id);
        Ok(links.len() != before)
    }

    async fn link_for(&self, device_id: &str) -> Result<Option<PhoneLink>> {
        let links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        Ok(links.iter().find(|l| l.device_id == device_id).cloned())
    }

    async fn may_be_another_members(&self, link: &PhoneLink) -> Result<bool> {
        let links = self.links.lock().unwrap_or_else(|e| e.into_inner());
        Ok(links.iter().any(|l| {
            l.profile_id != link.profile_id && l.bluetooth_address == link.bluetooth_address
        }))
    }

    async fn links(&self) -> Result<Vec<PhoneLink>> {
        Ok(self.links.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;

    fn link(device: &str) -> PhoneLink {
        PhoneLink {
            device_id: device.into(),
            profile_id: "member".into(),
            bluetooth_address: "70:4E:E0:F4:2E:EC".into(),
            bluetooth_name: "Emmanuel's A57".into(),
            linked_at: Utc::now(),
        }
    }

    #[tokio::test]
    async fn linking_again_replaces_and_unlinking_says_whether_there_was_one() {
        let links = MockPhoneLinks::default();
        links.link(&link("phone")).await.unwrap();
        links.link(&link("phone")).await.unwrap();
        assert_eq!(links.links().await.unwrap().len(), 1);
        assert!(links.unlink("phone").await.unwrap());
        assert!(!links.unlink("phone").await.unwrap());
        assert!(links.link_for("phone").await.unwrap().is_none());
    }
}
