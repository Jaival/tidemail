-- Phase 3 slice 4 (ADR 0004): Gmail drafts two-way sync.
-- `push_at` (engine clock, ms): save the draft to Gmail (`drafts.create` /
-- `drafts.update`) at this time; set 3 s after each local write, cleared
-- when Gmail has the newest revision. `sync_state` 1: the draft came from
-- Gmail (edited outside Tidemail; its HTML was simplified to text).
ALTER TABLE drafts ADD COLUMN push_at INTEGER;
CREATE INDEX drafts_push ON drafts(account_id, push_at) WHERE push_at IS NOT NULL;
CREATE INDEX drafts_gmail ON drafts(account_id, gmail_draft_id) WHERE gmail_draft_id IS NOT NULL;
