-- Downloads before this used <message>\<name>: two attachments with the same
-- name shared one file. Forget the old paths; each attachment downloads again
-- into <message>\<attachment id>\<name>. Old files stay on disk.
UPDATE attachments SET local_path = NULL WHERE local_path IS NOT NULL;
