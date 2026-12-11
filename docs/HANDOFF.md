# Tidemail handoff

Branch `phase3`, not pushed. History of every phase (benches, slice notes, per-slice open decisions): `docs/handoff/archive/2026-12-10.md`.

## Done

- Phase 3 "Compose" slices 0-8 (slice 8 autocomplete: `f1ed455`). Decisions: `docs/adr/0004-compose-and-drafts.md`.
- Fix plans 001-011 and 013 (`plans/README.md` has the status rows).
- UX fixes from the user's real-Gmail test: no-accounts screen `08c8118`, collapsible sidebar `7b1ba62`, toasts `1efa897`, compose formatting `5885b4b`, copy/menu in HTML mail `650e79e`, sign-out keep-or-delete `0f29593` (migration 0015), new-mail notifications `18da0cf`.
- Plan 012 Phase B code (`6a4671a`): a retried send searches Gmail for its own `Message-ID`. **Does not work against real Gmail** (see Phase A below and #7).
- Audience decided (2026-12-10): the app is for the user only. Unverified "In production" OAuth app, no Google verification.
- Privacy policy and homepage published from branch `gh-pages`: <https://jaival.github.io/tidemail/>, <https://jaival.github.io/tidemail/privacy.html> (source `docs/privacy.md`).
- Sign in offered when Google refuses the token (`ff0e4ac`, #5). Search clear button in the title bar (`0cf3de5`, #6; not yet checked by eye).

## Plan 012 Phase A results (real account, 2026-12-11)

Reported by the user or read back from Gmail with the Gmail connector.

| Check | Result | Seen |
|---|---|---|
| Send to self (To + Cc) | pass | One copy in Sent; Cc `+cc` kept |
| Attachment upload, `filename*` | pass | `résumé ✓ test.txt` arrived with its name |
| Reply-all threading | pass | Reply sent from Tidemail landed in the same Gmail thread; To and Cc as expected |
| Reply uses Reply-To | pass | User: Reply to a GitHub notification filled `reply+…@reply.github.com` |
| Drafts round trip | pass | Draft appeared in Gmail web; the web edit arrived in Tidemail; a draft send (`drafts.send`) left no draft |
| HTML part in Gmail web and Gmail app | pass | User: bold, list, link look right |
| Client `Message-ID` kept | **fail** | Gmail replaces it on `messages.send`, `drafts.create` and `drafts.send` (also rewrites `Date`); `drafts.send` returns a new message id. Throwaway test program, results on #7 |

## Next

1. #7: redesign the duplicate check (decided: send through a Gmail draft; on an unknown outcome, check whether the draft still exists — gone = sent, still there = send again, check failed = stay "may have been sent"). Replaces the `rfc822msgid:` search in `crates/sync/src/outbox.rs`.
2. Check the search clear button by eye in a release build (#6).
3. Plan 014: confirm the console shows "In production"; 8 days after the new sign-in, sync must still work without a new sign-in.
4. End-of-phase gate: release build and bench.

## Open decisions

- Issues to triage: #8 (stray spaces in the plain-text part), #9 (`prefetch: database is locked`).
- Sign-out does not revoke the Google grant.
- From the real-Gmail test log: Gmail 503 errors after the second start (2026-12-01). Not investigated. The `sign-in expired or revoked` errors match the old Testing-mode token.
- The user said sync "needs something more"; not discussed yet.
- Compose formatting: Markdown with buttons, or show formatting while typing (would change ADR 0004).
- Phase 2 leftovers: first-sync tray icon and long sign-in notice not checked by eye; re-sanitize untested; Enter right after typing in search can open nothing.
- Branch `mark-all-read` (`81916d5`, Shift+U) is not merged.

## Gotchas

- Project-wide rules (real mailbox, release exe, clipboard, line endings, `cargo fmt`, untracked files): `AGENTS.md` → Gotchas.
- A toast click works only while Tidemail runs (no COM activator).
- Screenshot scripts live in `%TEMP%\reader-shot` (outside the repo); they target the release exe.
- Gmail always replaces a client `Message-ID`; do not build on it.
- The Gmail connector's search index lags minutes behind; read a thread by id to check a fresh send.

## Read first

- Issue #7, `crates/sync/src/outbox.rs`, `crates/sync/src/drafts.rs`
- `plans/012-real-gmail-check-and-idempotent-send.md`, `plans/014-oauth-app-in-production.md`
- `docs/adr/0004-compose-and-drafts.md`
- `docs/SPEC.md`
