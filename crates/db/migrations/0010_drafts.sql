-- Phase 3 slice 3 (ADR 0004): local drafts. Compose saves here at once
-- (debounced while typing) and on Esc. `key` is made by compose when it
-- opens, so saves can run out of order and still land in one row;
-- `updated_at` (compose's clock, ms) is the revision: an older save never
-- overwrites a newer one.
--
-- A draft that is sent keeps its row with `outbox_id` set (hidden) until
-- Gmail confirms; when the send fails it shows in Drafts again. Discard sets
-- `discarded_at` (hidden); the row is deleted after the 5 s undo.
-- Gmail draft ids and `sync_state` are for slice 4 (two-way sync).
CREATE TABLE drafts (
  id               INTEGER PRIMARY KEY,
  key              TEXT NOT NULL UNIQUE,
  account_id       INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  thread_id        INTEGER REFERENCES threads(id) ON DELETE SET NULL, -- reply / forward target
  to_addr          TEXT NOT NULL,
  cc               TEXT NOT NULL,
  bcc              TEXT NOT NULL,
  subject          TEXT NOT NULL,
  body             TEXT NOT NULL,   -- Markdown source (plain text until slice 5)
  reply_json       TEXT,            -- ReplyRef
  snippet          TEXT NOT NULL,
  updated_at       INTEGER NOT NULL,
  outbox_id        INTEGER REFERENCES outbox(id) ON DELETE SET NULL,
  discarded_at     INTEGER,
  gmail_draft_id   TEXT,
  gmail_message_id TEXT,
  sync_state       INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX drafts_updated ON drafts(updated_at DESC);
CREATE INDEX drafts_thread ON drafts(thread_id) WHERE thread_id IS NOT NULL;
CREATE INDEX drafts_outbox ON drafts(outbox_id) WHERE outbox_id IS NOT NULL;
