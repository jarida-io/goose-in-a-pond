-- Health check-ins: when a member asked to be asked, and what they answered. Both are that
-- member's own: no household read, search index or memory pass selects from them.
CREATE TABLE IF NOT EXISTS check_in_plans (
    profile_id     TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
    enabled        INTEGER NOT NULL DEFAULT 0,
    every          TEXT NOT NULL CHECK (every IN ('day', 'weekday', 'week')),
    at             TEXT NOT NULL,
    days_json      TEXT NOT NULL DEFAULT '[]',
    questions_json TEXT NOT NULL DEFAULT '[]',
    next_at        TEXT,
    -- The timezone next_at was worked out in: a household that moves is asked at its new hour.
    zone           TEXT NOT NULL DEFAULT '',
    updated_at     TEXT NOT NULL
);
-- One row per member and day; a question they skipped is NULL.
CREATE TABLE IF NOT EXISTS check_ins (
    id         TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    asked_on   TEXT NOT NULL,
    sleep      INTEGER CHECK (sleep BETWEEN 1 AND 5),
    energy     INTEGER CHECK (energy BETWEEN 1 AND 5),
    mood       INTEGER CHECK (mood BETWEEN 1 AND 5),
    pain       INTEGER CHECK (pain BETWEEN 1 AND 5),
    note       TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (profile_id, asked_on)
);
