-- Sign-out that keeps the mail (UX fixes item 2): the account stays, read-only,
-- with no token and no sync until the user signs in again.
ALTER TABLE accounts ADD COLUMN signed_out INTEGER NOT NULL DEFAULT 0;
