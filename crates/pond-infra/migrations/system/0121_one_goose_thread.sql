-- One Goose thread per person: results that are nobody's in particular go to every member's own
-- thread (goose_thread.rs :: post_to_household), so the shared `goose-household` thread is folded
-- into those once.
--
-- Bound to a member: it was theirs alone, so its rows move to their thread as they are. Unbound:
-- everyone could read it, so each member, guests aside, gets a copy. Attachments and reasoning
-- go with their messages, because deleting the household thread cascades to them. With no member
-- to give it to, it stays as it is.

INSERT OR IGNORE INTO sessions
    (id, created_at, updated_at, title, profile_id, identification_source, surface)
SELECT 'goose-' || p.id, h.created_at, h.updated_at, 'Goose', p.id, 'explicit', 'goose'
  FROM sessions h
  JOIN profiles p
    ON p.id = h.profile_id
    OR (h.profile_id IS NULL AND p.role <> 'guest')
 WHERE h.id = 'goose-household';

-- A copy's rows need new ids, and its attachments and reasoning need to find them.
CREATE TEMP TABLE goose_household_copies AS
SELECT m.id AS old_id, p.id AS profile_id, lower(hex(randomblob(16))) AS new_id
  FROM session_messages m
  JOIN sessions h ON h.id = m.session_id AND h.profile_id IS NULL
  JOIN profiles p ON p.role <> 'guest'
 WHERE m.session_id = 'goose-household';

INSERT INTO session_messages
    (id, session_id, role, content, embedding, tool_call_id, tool_calls_json, created_at,
     prompt_tokens, completion_tokens, reasoning_tokens, note_json, liked)
SELECT c.new_id, 'goose-' || c.profile_id, m.role, m.content, m.embedding, m.tool_call_id,
       m.tool_calls_json, m.created_at, m.prompt_tokens, m.completion_tokens,
       m.reasoning_tokens, m.note_json, m.liked
  FROM goose_household_copies c
  JOIN session_messages m ON m.id = c.old_id;

INSERT INTO message_attachments
    (id, message_id, session_id, ordinal, mime_type, byte_size, file_path, created_at)
SELECT lower(hex(randomblob(16))), c.new_id, 'goose-' || c.profile_id, a.ordinal, a.mime_type,
       a.byte_size, a.file_path, a.created_at
  FROM goose_household_copies c
  JOIN message_attachments a ON a.message_id = c.old_id;

INSERT INTO session_thinking (id, message_id, session_id, block_index, content, created_at)
SELECT lower(hex(randomblob(16))), c.new_id, 'goose-' || c.profile_id, t.block_index, t.content,
       t.created_at
  FROM goose_household_copies c
  JOIN session_thinking t ON t.message_id = c.old_id;

DROP TABLE goose_household_copies;

UPDATE session_messages
   SET session_id = 'goose-' || (SELECT profile_id FROM sessions WHERE id = 'goose-household')
 WHERE session_id = 'goose-household'
   AND (SELECT profile_id FROM sessions WHERE id = 'goose-household') IS NOT NULL;

UPDATE message_attachments
   SET session_id = 'goose-' || (SELECT profile_id FROM sessions WHERE id = 'goose-household')
 WHERE session_id = 'goose-household'
   AND (SELECT profile_id FROM sessions WHERE id = 'goose-household') IS NOT NULL;

UPDATE session_thinking
   SET session_id = 'goose-' || (SELECT profile_id FROM sessions WHERE id = 'goose-household')
 WHERE session_id = 'goose-household'
   AND (SELECT profile_id FROM sessions WHERE id = 'goose-household') IS NOT NULL;

UPDATE memory_fragments
   SET session_id = 'goose-' || (SELECT profile_id FROM sessions WHERE id = 'goose-household')
 WHERE session_id = 'goose-household'
   AND (SELECT profile_id FROM sessions WHERE id = 'goose-household') IS NOT NULL;

UPDATE long_tasks
   SET origin_session_id = 'goose-' || (SELECT profile_id FROM sessions WHERE id = 'goose-household')
 WHERE origin_session_id = 'goose-household'
   AND (SELECT profile_id FROM sessions WHERE id = 'goose-household') IS NOT NULL;

-- A thread that just received the household's latest answer sorts by it.
UPDATE sessions
   SET updated_at = max(updated_at, (SELECT updated_at FROM sessions WHERE id = 'goose-household'))
 WHERE id IN (
       SELECT 'goose-' || p.id
         FROM sessions h
         JOIN profiles p
           ON p.id = h.profile_id
           OR (h.profile_id IS NULL AND p.role <> 'guest')
        WHERE h.id = 'goose-household');

DELETE FROM sessions
 WHERE id = 'goose-household'
   AND EXISTS (
       SELECT 1
         FROM sessions h
         JOIN profiles p
           ON p.id = h.profile_id
           OR (h.profile_id IS NULL AND p.role <> 'guest')
        WHERE h.id = 'goose-household');
