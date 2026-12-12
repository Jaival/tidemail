-- The Gmail draft a send was tried with while its outcome is unknown (timeout,
-- crash). Gmail removes a draft when it sends it: if this draft is gone, the
-- message was sent. Kept here because the draft import clears
-- `drafts.gmail_draft_id` for a draft that is gone.
ALTER TABLE outbox ADD COLUMN maybe_sent_draft TEXT;
