-- Who voted on a reply and when, and the one-line correction they gave with it.
-- `lesson_id` is the agent_notes lesson the correction became; undoing the correction removes it.
ALTER TABLE session_messages ADD COLUMN feedback_by TEXT REFERENCES profiles(id) ON DELETE SET NULL;
ALTER TABLE session_messages ADD COLUMN feedback_at TEXT;
ALTER TABLE session_messages ADD COLUMN correction TEXT;
ALTER TABLE session_messages ADD COLUMN lesson_id TEXT;
