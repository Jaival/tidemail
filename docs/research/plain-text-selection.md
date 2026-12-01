# Plain-text mail: selection and copy

Spike for plan 013, 2026-12-01, on `97fd93b` (gpui-component / gpui-base 0.9.0, release build,
one PC). The spike code is not committed.

## Question

Text in the native plain-text body (a GPUI `div`) cannot be selected or copied. Which component
should replace it, while keeping `plain_text_mono` and "Hide secrets in code"?

## Recommendation

**The read-only `Editor`** (`EditorState` with `Editor::readonly(true)`). It was the only
candidate whose selection was the exact source text in every test. It needs the checks under
"Open" before release; the main cost is a slower first paint of large bodies.

## Method

The sample has leading and trailing blanks, a long wrapped line, tabs, a key
(`sk_live_` + 32 characters), CJK, emoji, a Markdown fence, HTML-like text and log lines. Times
are the median of 3 runs. The GPUI candidates got mouse, key and scroll events through
`Window::dispatch_event`; the webview got mouse events through the DevTools protocol.

"Exact" compares the **selection** with the source, not the clipboard. For `Editor` and
`TextView` this is the text their copy handlers start from. An earlier version of the spike used
Ctrl+C and the clipboard; its copy results were unreliable and are not used. GPUI's Windows
clipboard calls return without an error when they cannot open the clipboard. That is the likely
cause, but it was not confirmed. **Ctrl+C into another app is not tested for any candidate.**

## Results

| Check | `div` (today) | 1. `TextView` (fenced Markdown) | 2. Read-only `Editor` | 3. WebView `<pre>` |
|---|---|---|---|---|
| Drag over wrapped lines | no | selects; result not a substring of the source (cause not checked) | pass | pass |
| Select all = source, LF | no | **fail**: one byte longer; after the copy handler's `trim()`, 5 bytes shorter | **pass** | `getSelection()` one byte shorter; `textContent` exact |
| Select all = source, CRLF (5 KB) | no | **fail** | **pass** | **fail** (both ways) |
| Key masked | yes | not in the spike, see below | yes | yes |
| Tabs visible | no | no | yes | yes |
| First paint, 5 KB | 16 ms | not comparable | 23 ms | 53 ms (load) |
| First paint, 20 KB | 25 ms | not comparable | 52 ms | 60 ms (load) |
| First paint, 200 KB | 142 ms | not comparable | **412 ms** | 145 ms (load) |
| Scroll frame p50, 200 KB | 1.9 ms | 7.7 ms | 0.8 ms | not measured |

- **First paint** runs from just before the component state is created to the end of the first
  frame's paint pass (CPU side, not the screen). `TextView` takes about 1 ms only because it
  parses in the background, so its text is not in that frame. The webview column is the time to
  the page-load event, without creating the webview (190-420 ms, once per run).
- **Scroll frame** is the CPU time from the start of the view's render to the end of its paint.
  It is not frame rate.
- **`TextView`** trims what it copies (gpui-base `text/text_view.rs`), so leading and trailing
  blanks are lost. The spike left the theme's code font at its default, so the key was not
  masked. The app sets that font to the masked one (`theme.rs`), so masking may work there; not
  tested. One of 13 runs after the clipboard code was removed stopped after the loading results
  and hit the 60 s limit. It did not happen again; cause unknown.
- **WebView**: the reader already serves the masked code font (`host.rs`, `page.rs`). Selecting
  works, but copying needs new code: browser shortcuts and context menus are off, and focus goes
  back to GPUI after each click (read in `host.rs`, not tested). HTML mail in the reader has the
  same limits, so it probably cannot be copied today either. Check that separately.

## Build steps

Estimate: about 60-100 lines plus tests, mostly in `crates/app/src/features/reader/mod.rs`.

1. Keep one `Entity<EditorState>` in `Reader`: soft wrap on; line numbers, folding and indent
   guides off. Create it once and set its value only when the body changes, not in `render`.
   Reset the selection and scroll position for each message.
2. In `body_area`, replace the `text-body` div with
   `Editor::new(&state).readonly(true).appearance(false).bordered(false)`. Keep the current
   font, size and paper colours. With `plain_text_mono` off, set the interface font explicitly:
   `Editor` uses the code font by default. Keep "Loading message…" as a plain `div`.
3. Decide the keys while the body has focus. The editor's `Input` context has its own bindings
   for keys such as Escape. The shell keeps its context, so `j`, `k` and `r` should still reach
   it; test this. Then decide how Up, Down, Enter, Escape and Ctrl+Z should behave.
4. Check the right-click menu: it should offer only actions that work on read-only text.
5. Tests: the editor's value and select-all equal the body (LF and CRLF); a new message replaces
   the text and clears the selection; typing and pasting do not change the text; the shell
   shortcuts work while the body has focus.

## Open

- **By hand:** copy with Ctrl+C into Notepad, then compare (blanks, tabs, emoji, CRLF). Check
  the shortcuts after a click in the body.
- **Large bodies:** 200 KB took about 270 ms longer to first paint than today. Measure how big
  real plain-text bodies are, and check the j/k budget, before adding a workaround such as a
  size limit.
- **Masked keys:** masking only changes how the key is drawn. Selecting it selects the real
  characters, so copying should give the real key. Confirm that this is wanted.
- **Accessibility** (screen readers) was not checked for any candidate.

Raw headers should use the same component when they are added.
