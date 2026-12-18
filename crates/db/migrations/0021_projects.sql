-- Phase 4 slice 4 (ADR 0005): projects. A project is the Gmail label
-- `Projects/<name>`; its threads get `p:<lowercase name>` in `thread_labels`
-- (joining accounts by name) and the display name in `threads.project`.
-- `write::index_all_projects` fills both for stored threads after this migration.
ALTER TABLE threads ADD COLUMN project TEXT;
