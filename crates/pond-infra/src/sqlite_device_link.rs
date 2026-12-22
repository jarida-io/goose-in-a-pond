//! SQLite-backed `DeviceLinkRequests` over the `device_link_requests` table (migration 0123).

use anyhow::{Context, Result};
use async_trait::async_trait;
use chrono::{DateTime, SecondsFormat, Utc};
use pond_core::user_data::domain::device_link::DeviceLinkRequest;
use pond_core::user_data::ports::device_link::DeviceLinkRequests;
use sqlx::{Pool, Sqlite};

pub struct SqliteDeviceLinkRequests {
    pool: Pool<Sqlite>,
}

impl SqliteDeviceLinkRequests {
    pub fn new(pool: Pool<Sqlite>) -> Self {
        Self { pool }
    }
}

/// Fixed-width UTC, so the stored times compare as text in the same order as in time.
fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parsed(text: &str) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(text)
        .with_context(|| format!("a stored link request time is not RFC 3339: {text}"))?
        .with_timezone(&Utc))
}

type Row = (String, String, String, String, String, String);

fn request_of(
    (id, device_id, device_name, profile_id, created, expires): Row,
) -> Result<DeviceLinkRequest> {
    Ok(DeviceLinkRequest {
        id,
        device_id,
        device_name,
        profile_id,
        created_at: parsed(&created)?,
        expires_at: parsed(&expires)?,
    })
}

const COLUMNS: &str = "id, device_id, device_name, profile_id, created_at, expires_at";

#[async_trait]
impl DeviceLinkRequests for SqliteDeviceLinkRequests {
    async fn open(&self, request: &DeviceLinkRequest) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "UPDATE device_link_requests SET status = 'replaced', decided_at = ? \
             WHERE device_id = ? AND status = 'open'",
        )
        .bind(stamp(request.created_at))
        .bind(&request.device_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO device_link_requests \
             (id, device_id, device_name, profile_id, created_at, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&request.id)
        .bind(&request.device_id)
        .bind(&request.device_name)
        .bind(&request.profile_id)
        .bind(stamp(request.created_at))
        .bind(stamp(request.expires_at))
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn open_requests(&self, now: DateTime<Utc>) -> Result<Vec<DeviceLinkRequest>> {
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM device_link_requests \
             WHERE status = 'open' AND expires_at > ? ORDER BY created_at"
        ))
        .bind(stamp(now))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(request_of).collect()
    }

    async fn open_request(
        &self,
        id: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<DeviceLinkRequest>> {
        let row: Option<Row> = sqlx::query_as(&format!(
            "SELECT {COLUMNS} FROM device_link_requests \
             WHERE id = ? AND status = 'open' AND expires_at > ?"
        ))
        .bind(id)
        .bind(stamp(now))
        .fetch_optional(&self.pool)
        .await?;
        row.map(request_of).transpose()
    }

    async fn close(
        &self,
        id: &str,
        approved: bool,
        by_device: &str,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE device_link_requests SET status = ?, decided_at = ?, decided_by = ? \
             WHERE id = ? AND status = 'open' AND expires_at > ?",
        )
        .bind(if approved { "approved" } else { "declined" })
        .bind(stamp(now))
        .bind(by_device)
        .bind(id)
        .bind(stamp(now))
        .execute(&self.pool)
        .await?;
        Ok(done.rows_affected() == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use crate::sqlite_profile::SqliteProfileRepository;
    use chrono::Duration;
    use pond_core::user_data::domain::profile::CreateProfileRequest;
    use pond_core::user_data::ports::profile::ProfileRepository;
    use tempfile::tempdir;

    async fn setup() -> (SqliteDeviceLinkRequests, String, tempfile::TempDir) {
        let tmp = tempdir().unwrap();
        let db = Database::init(tmp.path()).await.unwrap();
        let member = SqliteProfileRepository::new(db.system.clone())
            .create(CreateProfileRequest {
                display_name: "Emmanuel".to_string(),
                avatar_emoji: "E".to_string(),
            })
            .await
            .unwrap()
            .id;
        for device in ["dash-1", "dash-2"] {
            sqlx::query(
                "INSERT INTO devices (id, name, device_type, created_at, updated_at) \
                 VALUES (?, 'Pond dashboard', 'desktop', datetime('now'), datetime('now'))",
            )
            .bind(device)
            .execute(&db.system)
            .await
            .unwrap();
        }
        (
            SqliteDeviceLinkRequests::new(db.system.clone()),
            member,
            tmp,
        )
    }

    fn request(id: &str, device: &str, member: &str, now: DateTime<Utc>) -> DeviceLinkRequest {
        DeviceLinkRequest::new(
            id.into(),
            device.into(),
            "Pond dashboard".into(),
            member.into(),
            now,
        )
    }

    #[tokio::test]
    async fn a_request_round_trips_and_asking_again_replaces_it() {
        let (store, member, _tmp) = setup().await;
        let now = Utc::now();
        store
            .open(&request("r1", "dash-1", &member, now))
            .await
            .unwrap();
        store
            .open(&request("r2", "dash-1", &member, now))
            .await
            .unwrap();
        store
            .open(&request("r3", "dash-2", &member, now))
            .await
            .unwrap();
        let open = store.open_requests(now).await.unwrap();
        assert_eq!(
            open.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r2", "r3"]
        );
        let r2 = store.open_request("r2", now).await.unwrap().expect("open");
        assert_eq!(r2.device_id, "dash-1");
        assert_eq!(r2.profile_id, member);
        assert!(
            store.open_request("r1", now).await.unwrap().is_none(),
            "replaced"
        );
    }

    #[tokio::test]
    async fn a_request_is_answered_once_and_never_after_it_expires() {
        let (store, member, _tmp) = setup().await;
        let now = Utc::now();
        store
            .open(&request("r1", "dash-1", &member, now))
            .await
            .unwrap();
        assert!(store.close("r1", true, "phone", now).await.unwrap());
        assert!(
            !store.close("r1", false, "phone", now).await.unwrap(),
            "already answered"
        );
        store
            .open(&request("r2", "dash-2", &member, now))
            .await
            .unwrap();
        let later = now + Duration::minutes(11);
        assert!(store.open_requests(later).await.unwrap().is_empty());
        assert!(
            !store.close("r2", true, "phone", later).await.unwrap(),
            "expired"
        );
    }
}
