# Tidemail handoff

Branch `phase3`, 36 commits ahead of `origin/phase3` (not pushed). Latest: `6a4671a`. History of every phase (benches, slice notes, per-slice open decisions): `docs/handoff/archive/2026-12-10.md`.

## Done

- Phase 3 "Compose" slices 0-8 (slice 8 autocomplete: `f1ed455`). Decisions: `docs/adr/0004-compose-and-drafts.md`.
- Fix plans 001-011 and 013 (`plans/README.md` has the status rows).
- UX fixes from the user's real-Gmail test: no-accounts screen `08c8118`, collapsible sidebar `7b1ba62`, toasts `1efa897`, compose formatting `5885b4b`, copy/menu in HTML mail `650e79e`, sign-out keep-or-delete `0f29593` (migration 0015), new-mail notifications `18da0cf`.
- Plan 012 Phase B: a retried send searches Gmail for its own `Message-ID` first (`6a4671a`, `crates/sync/src/outbox.rs`).

## Next

1. Plan 012 Phase A (the user, real account). A2: send one message; Gmail "Show original" must show `@tidemail.invalid>`; check `rfc822msgid:` finds it seconds after the send. Then the real-Gmail checks: send to self, reply threading (Reply-To, Cc), drafts round trip (write here / edit in Gmail web / send), HTML part in other clients, attachment upload and `filename*`. Ask for pass/fail per item; do not record unreported items as passed.
2. Plan 014: operator steps in the Google console (OAuth app to "In production"; Testing mode expires refresh tokens after 7 days).
3. End-of-phase gate: release build and bench.

## Open decisions

- Plan 014: who the app is for (the user and a few testers, or the public). Not answered.
- `docs/privacy.md`: draft, untracked, not published. Sign-out does not revoke the Google grant.
- From the real-Gmail test log: `Google sign-in expired or revoked` after the first start, and Gmail 503 errors after the second. Not investigated.
- The user said sync "needs something more"; not discussed yet.
- Compose formatting: Markdown with buttons, or show formatting while typing (would change ADR 0004).
- Phase 2 leftovers: first-sync tray icon and long sign-in notice not checked by eye; re-sanitize untested; Enter right after typing in search can open nothing.
- Branch `mark-all-read` (`81916d5`, Shift+U) is not merged.

## Gotchas

- Project-wide rules (real mailbox, release exe, clipboard, line endings, `cargo fmt`, untracked files): `AGENTS.md` → Gotchas.
- A toast click works only while Tidemail runs (no COM activator).
- Screenshot scripts live in `%TEMP%\reader-shot` (outside the repo); they target the release exe.

## Read first

- `plans/012-real-gmail-check-and-idempotent-send.md`, `plans/014-oauth-app-in-production.md`
- `crates/sync/src/outbox.rs`
- `docs/adr/0004-compose-and-drafts.md`
- `docs/SPEC.md`
