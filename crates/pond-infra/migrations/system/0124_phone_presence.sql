-- A household member's phone, linked to the Bluetooth address it answers on, so the pond knows when
-- they are home (domain::phone_presence). Turned on and off from that phone; one link per device.
-- 0122 and 0123 are claimed by open pull requests (#981, #994).
CREATE TABLE IF NOT EXISTS phone_presence_links (
    device_id         TEXT PRIMARY KEY REFERENCES devices(id) ON DELETE CASCADE,
    profile_id        TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    bluetooth_address TEXT NOT NULL,
    bluetooth_name    TEXT NOT NULL,
    linked_at         TEXT NOT NULL
);
