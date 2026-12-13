-- Phase 4 slice 1 (ADR 0005): inbox groups. The group of an inbox thread is a
-- `thread_labels` key ('INBOX/main', ...) beside 'INBOX'; `write::regroup_all`
-- fills it for stored threads after this migration.

-- The user's choice for a sender ('ann@x.io') or a domain ('@x.io').
CREATE TABLE sender_groups (
  pattern TEXT PRIMARY KEY,            -- lowercase
  grp     INTEGER NOT NULL             -- 0 Main, 1 Updates, 2 Bulk
) WITHOUT ROWID;

-- Addresses the user has sent mail to (lowercase, without own accounts).
CREATE TABLE written_to (
  email TEXT PRIMARY KEY
) WITHOUT ROWID;

-- Regroup the threads of one sender.
CREATE INDEX messages_from ON messages(from_email, thread_id);
