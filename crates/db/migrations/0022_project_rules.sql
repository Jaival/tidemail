-- Phase 4 slice 5 (ADR 0005, plan 022): project rules and suggestions.

-- A confirmed rule: mail from a sender ('ann@x.io') or a domain ('@x.io')
-- goes to a project. `project` is the display name; the name joins accounts.
CREATE TABLE project_rules (
  pattern TEXT PRIMARY KEY,            -- lowercase
  project TEXT NOT NULL
) WITHOUT ROWID;

-- Senders whose project suggestion the user closed (×).
CREATE TABLE project_suggest_off (
  email TEXT PRIMARY KEY
) WITHOUT ROWID;

-- Suggestions look at the few threads in a project.
CREATE INDEX threads_project ON threads(project) WHERE project IS NOT NULL;
