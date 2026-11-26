-- Phase 3 slice 5 (ADR 0004): one signature per account, set in Tidemail,
-- in compose's Markdown subset. Empty: none.
ALTER TABLE accounts ADD COLUMN signature TEXT NOT NULL DEFAULT '';
