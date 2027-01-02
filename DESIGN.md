# Tidemail design

## Product identity

- **What and for whom:** a local-first Gmail client for Windows 11, for its one user. Speed is the main feature
  (`docs/SPEC.md`).
- **Feel:** fast, calm, keyboard-first.
- **Anchor:** the logo, "Rising tide": an envelope with water in it (`docs/design/logo/tidemail.svg`).
- **Constraints:** ADR 0001 (GPUI; the mail body is a WebView2 that draws above GPUI), ADR 0002 (layouts),
  ADR 0003 (colour apart from layout), contrast rules in `crates/app/src/theme/tests.rs`.

## Decisions

### 2026-12-12: two layouts, Tide and Command

Paper is removed (plan 017). The user works in Tide. Paper hid labels, account names and sign-in, and made every UI
change, capture run and benchmark cover a third layout. Its colours stay as two themes.

### 2026-12-12: own icons, "Tide"

Picked from four directions (`docs/design/prototypes/icons.html`): Lucide as it was, Fluent, Phosphor, own.

- **Signature:** water rises in the icon of the selected folder. The Inbox is the logo's envelope; Compose writes on
  a wave.
- Every icon in the app is our own (`docs/design/icons/`). The general icons (arrows, check, close, toasts, text
  formatting) were Lucide at first; redrawn the same day at the user's request. The window buttons stay as Windows
  draws them.
- **Drawing rules:** 20 x 20 grid, stroke 1.5, round caps and joins, no fill. Straight edges on .25 or .75, so they
  are sharp at 125 % scale (16 px = 20 device pixels). One colour: GPUI uses only the alpha of the SVG.
  Exceptions: Bold has stroke 2, the digits of the numbered list 1.25.
- **Tones:** info and success are circles, an error is a triangle, so the shape tells them apart without the colour.
- **States:** selected folder = water (`-on`). Starred mail = full star (`tide-star-fill`). For water elsewhere, see
  2026-12-24.
- Rejected: Fluent (makes the app look like Outlook), Phosphor (not its own, no good "Move to").

### 2026-12-12: minimum window height 640

Was 560. Below 640 an inline reply cannot show Send and three lines of text (plan 015).

### 2026-12-24: the "Open mail" look

Picked from two directions (`docs/design/prototypes/tide-refresh.html`). The old look felt dated: borders around every
pane, and mail on a light card in a dark window.

- One window colour and no pane borders. The open mail is a sheet, and the selected row joins it.
- Also: day headings in the list, attachment cards, folded quotes, an empty inbox with water. Command, search and
  Appearance follow the same look.
- **Water rule:** water shows where you are, and when the app is calm or working. So: the selected folder, the empty
  inbox, and sync. Nothing else.
- The look comes first, without motion. Sync and animations come after it.

## Ideas, not planned

- **Keys for the mouse-only reader tasks:** `o` open attachment, `i` load images from this sender, `n` / `p` next /
  previous message of the thread. Declined for now (2026-12-12). Until then these tasks need the mouse.
