CREATE TABLE IF NOT EXISTS butler_proactive_cursor (
    conversation_id INTEGER PRIMARY KEY REFERENCES conversation(id) ON DELETE CASCADE,
    pulse_position INTEGER NOT NULL DEFAULT 0,
    digest_position INTEGER NOT NULL DEFAULT 0,
    pulse_offset INTEGER NOT NULL DEFAULT -1,
    digest_offset INTEGER NOT NULL DEFAULT -1
);
CREATE TABLE IF NOT EXISTS butler_proactive_run (
    id TEXT PRIMARY KEY,
    trigger_kind TEXT NOT NULL,
    status TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    scanned INTEGER NOT NULL DEFAULT 0,
    conversation_id INTEGER,
    started_at INTEGER NOT NULL,
    finished_at INTEGER,
    trace_json TEXT NOT NULL DEFAULT '{}'
);
CREATE INDEX IF NOT EXISTS idx_proactive_run_time ON butler_proactive_run(started_at);
CREATE TABLE IF NOT EXISTS butler_proactive_item (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL CHECK(kind IN ('open_loop','milestone','prep_topic','proposal')),
    title TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    tracking_summary TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'active',
    source_conversation_id INTEGER NOT NULL,
    source_position INTEGER NOT NULL DEFAULT 0,
    source_message_id INTEGER,
    source_group_post_id INTEGER,
    owner_assistant_id INTEGER,
    event_date TEXT,
    calendar_type TEXT NOT NULL DEFAULT 'solar',
    yearly INTEGER NOT NULL DEFAULT 0,
    lead_days INTEGER NOT NULL DEFAULT 0,
    high_priority INTEGER NOT NULL DEFAULT 0,
    next_check_at TEXT,
    action_prompt TEXT NOT NULL DEFAULT '',
    prep_message_id INTEGER,
    revision INTEGER NOT NULL DEFAULT 1,
    updated_at INTEGER NOT NULL,
    UNIQUE(source_message_id,kind,title),
    UNIQUE(source_group_post_id,kind,title)
);
CREATE TABLE IF NOT EXISTS butler_proactive_delivery_queue (
    id INTEGER PRIMARY KEY,
    occurrence_key TEXT NOT NULL UNIQUE,
    item_id INTEGER NOT NULL REFERENCES butler_proactive_item(id) ON DELETE CASCADE,
    occurrence TEXT NOT NULL,
    stage TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    deliver_after INTEGER NOT NULL,
    morning INTEGER NOT NULL DEFAULT 0,
    researched INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL DEFAULT '',
    brief_message_id INTEGER,
    delivered_at INTEGER,
    conversation_id INTEGER,
    message_id INTEGER,
    fallback_reason TEXT,
    external_key TEXT,
    external_recipient TEXT,
    external_status TEXT,
    external_error TEXT,
    UNIQUE(item_id,occurrence,stage)
);
CREATE INDEX IF NOT EXISTS idx_proactive_queue_due ON butler_proactive_delivery_queue(status,deliver_after);
-- 本机复盘的依据，避免同一运行重复提醒，延迟发送前再核对任务。
CREATE TABLE IF NOT EXISTS butler_proactive_task_notice (
    item_id INTEGER PRIMARY KEY REFERENCES butler_proactive_item(id) ON DELETE CASCADE,
    task_id INTEGER NOT NULL,
    run_id TEXT NOT NULL,
    task_updated TEXT NOT NULL,
    UNIQUE(task_id, run_id, task_updated)
);
CREATE TABLE IF NOT EXISTS butler_proactive_wake_retry (
    queue_id INTEGER PRIMARY KEY REFERENCES butler_proactive_delivery_queue(id) ON DELETE CASCADE,
    retry_at INTEGER NOT NULL,
    failure_count INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS butler_proactive_memory_change (
    memory_id INTEGER PRIMARY KEY REFERENCES butler_memory(id) ON DELETE CASCADE,
    written_revision INTEGER NOT NULL,
    previous TEXT
);
CREATE TABLE IF NOT EXISTS butler_memory_hygiene_cursor (
    scope_type TEXT NOT NULL CHECK(scope_type IN ('global','assistant','group')),
    scope_id INTEGER NOT NULL DEFAULT 0,
    last_digest TEXT NOT NULL DEFAULT '',
    last_tidied_at INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(scope_type, scope_id)
);
CREATE TABLE IF NOT EXISTS butler_proactive_memory_tidy_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL DEFAULT '',
    scope_type TEXT NOT NULL CHECK(scope_type IN ('global','assistant','group')),
    scope_id INTEGER NOT NULL DEFAULT 0,
    action TEXT NOT NULL CHECK(action IN ('update','forget')),
    primary_memory_id INTEGER,
    primary_written_revision INTEGER,
    reason TEXT NOT NULL DEFAULT '',
    before_json TEXT NOT NULL,
    after_json TEXT,
    created_at INTEGER NOT NULL,
    undone_at INTEGER
);
CREATE INDEX IF NOT EXISTS idx_proactive_memory_tidy_scope
    ON butler_proactive_memory_tidy_log(scope_type, scope_id, created_at DESC);
CREATE TABLE IF NOT EXISTS butler_proactive_acceptance (
    uuid TEXT PRIMARY KEY REFERENCES butler_proactive_item(uuid) ON DELETE CASCADE,
    conversation_id INTEGER NOT NULL, assistant_id INTEGER NOT NULL, prompt TEXT NOT NULL,
    accepted_at INTEGER NOT NULL, status TEXT NOT NULL, message_id INTEGER, error TEXT
);
CREATE TABLE IF NOT EXISTS butler_proactive_evidence (
    conversation_id INTEGER NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
    source_position INTEGER NOT NULL, kind TEXT NOT NULL, quote TEXT NOT NULL,
    PRIMARY KEY(conversation_id,source_position,kind,quote)
);
CREATE TABLE IF NOT EXISTS butler_proactive_source (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    item_id INTEGER NOT NULL REFERENCES butler_proactive_item(id) ON DELETE CASCADE,
    conversation_id INTEGER NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
    message_id INTEGER REFERENCES message(id) ON DELETE CASCADE,
    group_post_id INTEGER REFERENCES butler_chat_group_message(id) ON DELETE CASCADE,
    quote TEXT NOT NULL,
    CHECK ((message_id IS NULL) != (group_post_id IS NULL)),
    UNIQUE(item_id,message_id,quote),
    UNIQUE(item_id,group_post_id,quote)
);
CREATE TABLE IF NOT EXISTS butler_proactive_watch (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    watch_kind TEXT NOT NULL CHECK(watch_kind IN ('pr_mr','repo','project','external_thread','custom')),
    title TEXT NOT NULL,
    target_ref TEXT NOT NULL,
    check_instruction TEXT NOT NULL DEFAULT '',
    check_interval_hours INTEGER NOT NULL DEFAULT 6,
    next_check_at INTEGER NOT NULL,
    last_checked_at INTEGER,
    pending_check_run TEXT,
    last_state_json TEXT NOT NULL DEFAULT '{}',
    last_summary TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'active' CHECK(status IN ('active','paused','resolved')),
    source_conversation_id INTEGER,
    source_message_id INTEGER,
    owner_assistant_id INTEGER,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(watch_kind, target_ref)
);
CREATE INDEX IF NOT EXISTS idx_proactive_watch_due ON butler_proactive_watch(status, next_check_at);

-- 与定时任务提醒一样，只在核查设备保存依据。删除关注对象后仍需识别并撤销旧队列。
CREATE TABLE IF NOT EXISTS butler_proactive_watch_notice (
    queue_id INTEGER PRIMARY KEY REFERENCES butler_proactive_delivery_queue(id) ON DELETE CASCADE,
    watch_uuid TEXT NOT NULL,
    snapshot_hash BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_proactive_watch_notice ON butler_proactive_watch_notice(watch_uuid);

-- 跨会话汇总型建议（用量异常、可沉淀 Skill 等）的模式去重与状态指纹。
CREATE TABLE IF NOT EXISTS butler_proactive_pattern_notice (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    item_id INTEGER NOT NULL UNIQUE REFERENCES butler_proactive_item(id) ON DELETE CASCADE,
    pattern_key TEXT NOT NULL,
    state_fingerprint TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_proactive_pattern_key ON butler_proactive_pattern_notice(pattern_key, created_at DESC);
