# 0002: Three layout presets (Tide, Command, Paper)

Date: 2026-11-11. Status: accepted. Amended 2026-12-12: Paper removed; 2026-12-24: the sheet, and plain text off the paper (see the end).

## Context

The Phase 1G-A UI is a plain three-pane shell on the default `gpui-component` theme. Four directions were mocked up. Three were kept, and the user chooses between them at run time instead of the project picking one.

## Decision

The app ships three presets. A preset is **data** (`PresetSpec`), not a separate shell: one `Shell`, one `ThreadList`, one `Reader`, each reading the spec of the active preset.

| | Tide (default) | Command | Paper |
|---|---|---|---|
| Navigation | Sidebar, 208 px | Tabs in the title bar | Icon rail, 44 px |
| Row | Two lines, 56 px | One line, 32 px | Three lines + avatar, 76 px |
| Reader | Right pane, always shown | Replaces the list on Enter, Esc returns | Right pane, always shown, wide |
| j / k | Opens the thread | Moves the selection; opens only while reading | Opens the thread |
| Accent | Teal | Violet | Terracotta, serif display font |
| Extra | | Key-hint bar at the bottom | |

```rust
pub enum Preset { Tide, Command, Paper }          // settings.json "preset"
pub struct PresetSpec {
    pub nav: NavStyle,            // Sidebar | Tabs | Rail
    pub row: RowStyle,            // TwoLine | OneLine | ThreeLine
    pub row_height: f32,
    pub reader: ReaderPlacement,  // Split | Replace
    pub open_on_move: bool,
    pub hint_bar: bool,
    pub display_font: &'static str,
    pub dark: Palette,
    pub light: Palette,
}
```

- **Preset and theme mode are independent.** Every preset has a dark and a light palette; System / Light / Dark still picks between them.
- **Selection and reading are split.** `AppState::selected` is the current thread in every preset. New `AppState::reading` says the reader is on screen. `select()` moves the selection without marking read; `open()` selects, marks read and sets `reading`. With `open_on_move` the list calls `open()` on j/k (Tide, Paper). Without it, j/k call `select()` unless `reading` is already true (Command).
- **Navigation is one model, three renderers.** `nav::items()` builds the entries (unified mailboxes, accounts, user labels, unread counts); `sidebar`, `tabs` and `rail` draw them. Tabs and the rail cannot show every label, so both open a "Go to label" picker (`g l`, overlay `GoPicker`). Account dots in tabs and the rail filter the view to one account.
- **Mail body is always on a light "paper" surface**, in every preset and both modes. Inverting HTML mail colours breaks too many messages. (Since 2026-12-24 only HTML mail.)
- **Toasts never sit over the webview.** Tide and Paper: bottom of the list pane. Command: in the hint bar.
- **Switching is live** (palette entry "Layout"), with no restart. `--preset <name>` overrides the setting for one run (bench, screenshots).

## Consequences

- Every speed budget applies to every preset. `bench-all` runs the app bench once per preset; the scroll step is 3 rows of the active preset. In Command the j/k bench presses Enter once first, then measures j/k while reading.
- `ROW_HEIGHT` becomes `PresetSpec::row_height`. `uniform_list` still gets one height per view.
- Additions to the frozen 1G-B contract (applied by the main thread before the agents start): `AppState::{reading, select, close_reader, set_preset}`, `Settings::preset`, `Overlay::GoPicker`, `StateEvent::ReadingChanged`, actions `GoLabel` and `CloseReader`.
- Cost: about 600–800 more lines of UI code than one layout, and every visual check runs 3 presets × 2 modes.
- `docs/SPEC.md` feature 2 ("Three panes") is now the Tide preset; Command and Paper depart from it on purpose.
- Rejected: a fourth "Console" direction (column table over a preview pane). Highest cost, and the preview pane is short for long mail.

## Amended 2026-12-12: Paper removed

Two layouts remain: Tide and Command. The text above keeps the original decision.

- **Why:** the user works in Tide. Paper hid labels, account names and sign-in, and made every UI change, capture run and benchmark cover a third layout.
- **Gone:** `Preset::Paper`, `NavStyle::Rail`, `RowStyle::ThreeLine`, `PresetSpec::display_font`. Search is always in the title bar.
- **Kept:** Paper's colours, as the themes `paper-dark` and `paper-light` (ADR 0003). Removed 2026-12-24.
- `"preset": "paper"` in an old `settings.json` loads as Tide; the other settings stay.

## Amended 2026-12-24: the sheet, and plain text off the paper

Part of the "Open mail" look (`DESIGN.md`). Applies to both layouts.

- **One window colour, no pane borders.** Title bar, navigation, list and hint bar share `window`. The open mail, a new message and the reader's empty state are a `sheet` with round corners, 8 px from the window's edges. In High contrast the sheet is as black as the window, so it has a border.
- **Only HTML mail is on light paper**, in every theme, for the reason above. Plain-text mail has no colours of its own to break, so it is on the sheet in the text colour. A white card for a short text was the brightest thing in a dark window.
- **Plain text has a widest line:** about 72 letters in the interface font, 78 columns in the code font, so mail that its sender wrapped keeps its lines. HTML mail uses the whole column.
- **The webview stays inside the paper.** It is drawn above GPUI and has square corners, so the paper leaves 2 px around it inside its round edge.
- **The project has its own row under the subject** ("Add to project", the suggestion of ADR 0005, or the project's name). It took the place of the toolbar's Project button; `p` is the same.
- **The selected row has the colour of the sheet.** In Tide it is square on the right and meets the sheet, so the open mail and its row are one surface. In High contrast it has a line around it.
- **Tide's row is 62 px** (was 56), with the sender's initial in a ring of the account's colour. The ring took the place of the unread dot and of the account bar: unread is bold text and the date in the accent.
- **Tide's list has day headings** (32 px): Today, Yesterday, Earlier this week, Last week, then months. Its items have two heights, so it is a `v_virtual_list`; Command, the search results and Drafts keep a `uniform_list` and have no headings.
- **Command's row is 36 px** (was 32): unread dot at the start, account dot before the date. It has a header above the list now, like Tide.
- **Command reads and writes on a centred sheet**, at most 780 px wide at 100 % text size. A line of mail over the whole window is too long to read.
