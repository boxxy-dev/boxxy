-- Archiving and undoable deletion of conversations, and a search through what was said in them.

ALTER TABLE sessions ADD COLUMN archived_at DATETIME;
ALTER TABLE sessions ADD COLUMN trashed_at DATETIME;

-- What the user and the characters said, without tool calls and commands
CREATE VIEW claw_event_text AS
SELECT
    id,
    session_id,
    COALESCE(
        json_extract(event_json, '$.User.content'),
        json_extract(event_json, '$.Diagnosis.content'),
        json_extract(event_json, '$.Suggested.diagnosis')
    ) AS body
FROM claw_events
WHERE json_valid(event_json)
  AND (event_json LIKE '{"User"%' OR event_json LIKE '{"Diagnosis"%' OR event_json LIKE '{"Suggested"%');

CREATE VIRTUAL TABLE claw_events_fts USING fts5(
    body,
    content='claw_event_text',
    content_rowid='id'
);

CREATE TRIGGER claw_events_ai AFTER INSERT ON claw_events BEGIN
    INSERT INTO claw_events_fts(rowid, body)
    SELECT id, body FROM claw_event_text WHERE id = new.id AND body IS NOT NULL;
END;

-- Before, because the view can no longer read the row afterwards
CREATE TRIGGER claw_events_bd BEFORE DELETE ON claw_events BEGIN
    INSERT INTO claw_events_fts(claw_events_fts, rowid, body)
    SELECT 'delete', id, body FROM claw_event_text WHERE id = old.id AND body IS NOT NULL;
END;

INSERT INTO claw_events_fts(rowid, body)
SELECT id, body FROM claw_event_text WHERE body IS NOT NULL;
