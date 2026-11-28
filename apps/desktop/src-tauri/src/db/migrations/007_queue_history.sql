-- Persistent queue history: the queues the user builds, so one interrupted by
-- closing the app or a crash can be resumed from the Queue page.
--
-- No WebDAV URLs are stored anywhere here: they are ephemeral tokens served by
-- MEGAcmd. Items keep only the source-namespaced key (Mega bare path, local
-- `file://` + path -- see src/lib/utils/source-key.ts, opaque identifier) and
-- the display name; Mega items are re-resolved when the queue is resumed.
--
-- signature: SHA-256 (hex) of the length-prefixed ordered item keys. UNIQUE, so
--   starting the same set of items again updates the row instead of duplicating it.
-- complete: 0 while the items are being (re)written, 1 once ALL of them are in.
--   Written LAST, because several execute() calls cannot be made atomic through
--   the sqlx pool. Readers ignore complete = 0 rows; the writer repairs or
--   prunes them.
-- current_index: index of the item last started (updated at every playAt).
-- finished: 1 once the last item reached EOF.
-- Timestamps are UTC `datetime('now')` like watched_files.watched_at.
-- Items are deleted explicitly (SQLite foreign keys are off by default).
CREATE TABLE IF NOT EXISTS saved_queues (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    signature TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
    current_index INTEGER NOT NULL DEFAULT 0,
    item_count INTEGER NOT NULL,
    finished INTEGER NOT NULL DEFAULT 0,
    complete INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS saved_queue_items (
    queue_id INTEGER NOT NULL,
    position INTEGER NOT NULL,
    source_key TEXT NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (queue_id, position)
);

CREATE INDEX IF NOT EXISTS idx_saved_queues_updated ON saved_queues(updated_at DESC);
