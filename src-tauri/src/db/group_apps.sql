CREATE TABLE IF NOT EXISTS group_app_record (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    operation_id TEXT UNIQUE NOT NULL,
    group_id INTEGER NOT NULL REFERENCES butler_chat_group(id) ON DELETE CASCADE,
    plugin TEXT NOT NULL, collection TEXT NOT NULL, record_key TEXT NOT NULL,
    message_id INTEGER REFERENCES butler_chat_group_message(id) ON DELETE CASCADE,
    data TEXT NOT NULL, deleted INTEGER NOT NULL DEFAULT 0,
    revision INTEGER NOT NULL, updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS group_app_latest ON group_app_record
    (group_id, plugin, collection, record_key, revision DESC, updated_at DESC, operation_id DESC);
CREATE VIEW IF NOT EXISTS group_app_current AS
    SELECT r.* FROM group_app_record r WHERE NOT EXISTS (
        SELECT 1 FROM group_app_record n WHERE n.group_id=r.group_id AND n.plugin=r.plugin
        AND n.collection=r.collection AND n.record_key=r.record_key
        AND (n.revision,n.updated_at,n.operation_id)>(r.revision,r.updated_at,r.operation_id)
    );
-- Capture the audience on the sending device. Replicas import that exact snapshot.
CREATE TABLE IF NOT EXISTS group_app_receipt (
    id INTEGER PRIMARY KEY AUTOINCREMENT, message_id INTEGER NOT NULL REFERENCES butler_chat_group_message(id) ON DELETE CASCADE,
    assistant_id INTEGER NOT NULL, name TEXT NOT NULL, confirmed INTEGER NOT NULL,
    UNIQUE(message_id, assistant_id, confirmed)
);
-- Pending evidence stays local to the running turn.
CREATE TABLE IF NOT EXISTS group_app_input (
    turn_id INTEGER NOT NULL REFERENCES butler_chat_group_turn(id) ON DELETE CASCADE,
    message_id INTEGER NOT NULL REFERENCES butler_chat_group_message(id) ON DELETE CASCADE,
    after_output_id INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(turn_id,message_id)
);
CREATE TRIGGER IF NOT EXISTS group_app_remove_records AFTER DELETE ON butler_chat_group BEGIN
    DELETE FROM group_app_record WHERE group_id=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS group_app_remove_post AFTER DELETE ON butler_chat_group_message BEGIN
    DELETE FROM group_app_receipt WHERE message_id=OLD.id;
    DELETE FROM group_app_input WHERE message_id=OLD.id;
    DELETE FROM group_app_record WHERE message_id=OLD.id;
END;
CREATE TRIGGER IF NOT EXISTS group_app_remove_input AFTER DELETE ON butler_chat_group_turn BEGIN
    DELETE FROM group_app_input WHERE turn_id=OLD.id;
END;
