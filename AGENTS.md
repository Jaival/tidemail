## Agent skills

### Issue tracker

Issues and specs live in GitHub Issues for `Jaival/tidemail`. See `docs/agents/issue-tracker.md`.

### Triage labels

Use the five canonical labels: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, and `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Use the single-context layout with root `GLOSSARY.md` and `docs/adr/`. See `docs/agents/domain.md`.

## Checks

- Build: `cargo build --workspace`
- Lint: `cargo clippy --workspace --all-targets -- -D warnings`
- Test: `cargo test --workspace`; narrow with `cargo test -p <crate>`

## Gotchas

- Never test with the user's real mail database. Use a copy of `bench.db` (fake mail); open the original read-only.
- The user may be running `target\release\tidemail.exe` with their real mailbox. Do not stop it; it also locks the exe, so build debug or into another target folder.
- Do not use the system clipboard in tests without asking. If a test must, save and restore it.
- The working tree mixes CRLF and LF. Keep each file's line endings. Do not run `cargo fmt`: `cargo fmt --check` already fails on unrelated files (e.g. `bench.rs`).
- `plans/` and `.claude/` are untracked, so a new worktree does not have them. Work that needs them runs in the main checkout.
