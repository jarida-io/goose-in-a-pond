-- A paired device (a dashboard) asking to become a household member's, answered from that member's
-- own device (domain::device_link). One open request per device: asking again closes the earlier.
CREATE TABLE IF NOT EXISTS device_link_requests (
    id          TEXT PRIMARY KEY,
    device_id   TEXT NOT NULL REFERENCES devices(id) ON DELETE CASCADE,
    device_name TEXT NOT NULL,
    profile_id  TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    status      TEXT NOT NULL DEFAULT 'open'
                CHECK (status IN ('open', 'approved', 'declined', 'replaced')),
    created_at  TEXT NOT NULL,
    expires_at  TEXT NOT NULL,
    decided_at  TEXT,
    decided_by  TEXT
);
CREATE INDEX IF NOT EXISTS idx_device_link_requests_open ON device_link_requests (status, expires_at);
