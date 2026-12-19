# Review rules

Tidemail is a Windows Gmail client (Rust, GPUI, SQLite) that runs on a real mailbox. CI runs build, clippy and tests, so do not repeat those.

## Important (always)
- Any path where one message can be sent twice, or mail can be lost or sent to the wrong people. A send goes through a Gmail draft, so a retry after a lost answer can tell it was sent (`crates/sync/src/outbox.rs:7-9`, `:240-251`). The unknown outcome is `ApiError::MaybeSent` (`crates/app/src/gmail_adapter.rs:54`). Flag any change that clears or skips `maybe_sent_draft`, or retries a send some other way.
- Any change that deletes or rewrites local mail, or edits a migration that already shipped. Migrations run on the user's real database (`crates/db/src/lib.rs:16`). Add a new numbered file in `crates/db/migrations/` instead.
- Any sanitizer or reader change that lets scripts, forms or unsafe URL schemes into a message body (`crates/render/src/lib.rs:31`, `crates/app/src/features/reader/host.rs:84`). Bump `SANITIZER_VERSION` on every sanitizer change.
- Race bugs are a pattern here, so check for more of them: `1da3e6c` (lock order), `fce383c` (undo against the sender), `67ecf61` (project promotion). When you find one, search for the same shape in `crates/sync/src/actions.rs`, `crates/sync/src/syncer.rs` and `crates/sync/src/queue.rs`.

## Check these paths
- `crates/sync/src/actions.rs`: optimistic local apply, 5 s undo, retries. Check that undo and the sender cannot take the same row, and that a 404 on a gone thread is dropped, not retried (`0723095`).
- `crates/db/src/lib.rs:58`: transactions are `Immediate` to avoid "database is locked". A plain `BEGIN` that reads first can fail at once.
- `crates/sync/src/syncer.rs` (`apply_project_rules`, `full_diff`): they change which mail is stored and where it is filed. Ids with the `local-` prefix must survive a full diff.
- `crates/gmail/src/auth.rs`, `crates/gmail/src/tokens.rs`: tokens must not appear in logs or errors.
- Tests that need a mailbox use a copy of the fake-mail bench database, never the real database (AGENTS.md, Gotchas).

## Nits (at most five, one line each)
- A changed file's line endings (the tree mixes CRLF and LF). Do not ask for `cargo fmt`.
- Comments that say what the code does, not why.
- A new ADR or handoff note missing for a design change.
- Skip: `vendor/`, font files, `docs/design/` art.
