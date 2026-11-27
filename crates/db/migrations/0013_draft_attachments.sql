-- Phase 3 slice 7 (ADR 0004): files attached to a draft. Each file is a
-- copy in `<data>\outbox\<draft key>\` made when it was attached; `path` is
-- that copy. Rows are replaced as a set whenever the draft row is written
-- (newest revision wins, like the draft's other fields). Folders of drafts
-- that are gone are deleted by the engine's sweep.
CREATE TABLE draft_attachments (
  draft_id  INTEGER NOT NULL REFERENCES drafts(id) ON DELETE CASCADE,
  position  INTEGER NOT NULL,
  filename  TEXT NOT NULL,
  mime_type TEXT NOT NULL,
  size      INTEGER NOT NULL,
  path      TEXT NOT NULL,
  PRIMARY KEY (draft_id, position)
);
