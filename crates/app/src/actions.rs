//! Every keyboard action and its default key. The Ctrl+K palette lists this table.

use gpui_kit::component::input::Escape;
use gpui_kit::{actions, Action, App, KeyBinding};
use serde::Deserialize;

actions!(
    tidemail,
    [
        SelectNext,
        SelectPrev,
        OpenThread,
        Archive,
        Trash,
        ToggleStar,
        ToggleRead,
        MarkAllRead,
        ArchiveAll,
        PickLabel,
        PickMove,
        PickProject,
        FocusSearch,
        CommandPalette,
        GoInbox,
        GoArchive,
        GoMain,
        GoUpdates,
        GoBulk,
        GoProject,
        GoLabel,
        PickGroup,
        CloseReader,
        Undo,
        Dismiss,
        SyncNow,
        ToggleActivity,
        TextLarger,
        TextSmaller,
        TextReset,
        ComposeNew,
        Reply,
        ReplyAll,
        Forward,
        SendMail,
        FocusNextField,
        FocusPrevField,
        DiscardDraft,
        NextMisspelling,
        AttachFile,
        SpellMenu,
        SpellAdd,
        SpellIgnore,
        FormatBold,
        FormatItalic,
        ReaderCopy,
        ReaderSelectAll,
        SuggestNext,
        SuggestPrev,
        SuggestAccept,
        SuggestClose,
    ]
);

/// Spell menu: replace the misspelled word at the caret with `text`.
#[derive(Clone, PartialEq, Deserialize, Action)]
#[action(namespace = tidemail, no_json)]
pub struct SpellReplace {
    pub text: String,
}

/// Key context of the shell root; all bindings apply inside it.
pub const CONTEXT: &str = "Tidemail";
/// Shell root context while a text input (search, compose) has focus: no
/// single-key bindings, so letters reach the input.
pub const SEARCH_CONTEXT: &str = "TidemailSearch";
/// Shell root context while a picker is open: only the keys a picker uses,
/// so letters reach its filter input.
pub const PICKER_CONTEXT: &str = "TidemailPicker";
/// Added to the shell root's context while the reader is open.
pub const READING: &str = "reading";

/// Key context around the reader's plain-text body (a read-only editor).
pub const READER_TEXT: &str = "TidemailReaderText";
const READER_TEXT_INPUT: &str = "TidemailReaderText > Input";

/// An input inside the compose form.
const COMPOSE_INPUT: &str = "TidemailCompose > Input";
/// An address field while its suggestions show.
const SUGGEST_INPUT: &str = "TidemailSuggest > Input";

/// The From button of compose, while there is more than one account. Space
/// and Enter click it, like every focused button.
pub const COMPOSE_FROM: &str = "TidemailComposeFrom";

/// (keys as shown to the user, description) for the palette, in its order.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("c", "Compose"),
    ("r", "Reply"),
    ("a", "Reply all"),
    ("f", "Forward"),
    ("e", "Archive"),
    ("#", "Trash"),
    ("s", "Star / unstar"),
    ("u", "Mark read / unread"),
    ("Shift+U", "Mark all read in view"),
    ("Shift+E", "Archive all in inbox group…"),
    ("l", "Label…"),
    ("v", "Move to…"),
    ("p", "Project…"),
    ("t", "Inbox group for this sender…"),
    ("/", "Search"),
    ("g i", "Go to inbox"),
    ("g a", "Go to archive"),
    ("1", "Inbox: Main"),
    ("2", "Inbox: Updates"),
    ("3", "Inbox: Bulk"),
    ("g p", "Go to project…"),
    ("g l", "Go to label…"),
    ("F5", "Sync now"),
    ("Ctrl+J", "Activity: what runs and what waits"),
    ("Ctrl+Z", "Undo"),
    ("Ctrl+=", "Larger text"),
    ("Ctrl+-", "Smaller text"),
    ("Ctrl+0", "Normal text size"),
    // In compose.
    ("Ctrl+Shift+A", "Attach files"),
    ("Ctrl+B", "Bold (in the message text)"),
    ("Ctrl+I", "Italic (in the message text)"),
    ("F7", "Next misspelling"),
    ("Ctrl+Shift+D", "Discard draft"),
    // Nobody runs these from a palette.
    ("j", "Next thread"),
    ("k", "Previous thread"),
    ("Enter", "Open thread"),
    ("Esc", "Close reader"),
    ("Ctrl+K", "Command palette"),
];

pub fn bind_keys(cx: &mut App) {
    let c = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("j", SelectNext, c),
        KeyBinding::new("down", SelectNext, c),
        KeyBinding::new("k", SelectPrev, c),
        KeyBinding::new("up", SelectPrev, c),
        KeyBinding::new("enter", OpenThread, c),
        KeyBinding::new("e", Archive, c),
        KeyBinding::new("#", Trash, c),
        KeyBinding::new("shift-3", Trash, c),
        KeyBinding::new("s", ToggleStar, c),
        KeyBinding::new("u", ToggleRead, c),
        KeyBinding::new("shift-u", MarkAllRead, c),
        KeyBinding::new("shift-e", ArchiveAll, c),
        KeyBinding::new("l", PickLabel, c),
        KeyBinding::new("v", PickMove, c),
        KeyBinding::new("p", PickProject, c),
        KeyBinding::new("/", FocusSearch, c),
        KeyBinding::new("ctrl-k", CommandPalette, c),
        KeyBinding::new("g i", GoInbox, c),
        KeyBinding::new("g a", GoArchive, c),
        KeyBinding::new("1", GoMain, c),
        KeyBinding::new("2", GoUpdates, c),
        KeyBinding::new("3", GoBulk, c),
        KeyBinding::new("t", PickGroup, c),
        KeyBinding::new("ctrl-z", Undo, c),
        KeyBinding::new("g p", GoProject, c),
        KeyBinding::new("g l", GoLabel, c),
        KeyBinding::new("f5", SyncNow, c),
        KeyBinding::new("f5", SyncNow, Some(SEARCH_CONTEXT)),
        KeyBinding::new("f5", SyncNow, Some(PICKER_CONTEXT)),
        // The HTML body: focus stays in GPUI, so the shell copies for it.
        // A focused input or plain-text body keeps its own (deeper) keys.
        KeyBinding::new("ctrl-c", ReaderCopy, c),
        KeyBinding::new("ctrl-a", ReaderSelectAll, c),
        KeyBinding::new("c", ComposeNew, c),
        KeyBinding::new("r", Reply, c),
        KeyBinding::new("a", ReplyAll, c),
        KeyBinding::new("f", Forward, c),
        KeyBinding::new("escape", Dismiss, c),
        // After Dismiss: at equal depth the later binding wins.
        KeyBinding::new("escape", CloseReader, Some("Tidemail && reading")),
        KeyBinding::new("ctrl-k", CommandPalette, Some(SEARCH_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(PICKER_CONTEXT)),
        KeyBinding::new("up", SelectPrev, Some(PICKER_CONTEXT)),
        KeyBinding::new("enter", OpenThread, Some(PICKER_CONTEXT)),
        KeyBinding::new("escape", Dismiss, Some(PICKER_CONTEXT)),
        KeyBinding::new("ctrl-k", CommandPalette, Some(PICKER_CONTEXT)),
        // A click in a plain-text body focuses its editor, which would keep
        // these keys. Same depth, registered later: ours win.
        KeyBinding::new("down", SelectNext, Some(READER_TEXT_INPUT)),
        KeyBinding::new("up", SelectPrev, Some(READER_TEXT_INPUT)),
        // Inside compose these replace the input's own Ctrl+Enter (newline)
        // and Tab (indent): same depth, registered later, so they win.
        KeyBinding::new("ctrl-enter", SendMail, Some(COMPOSE_INPUT)),
        KeyBinding::new("tab", FocusNextField, Some(COMPOSE_INPUT)),
        KeyBinding::new("shift-tab", FocusPrevField, Some(COMPOSE_INPUT)),
        // From is no input: it needs the form's keys of its own.
        KeyBinding::new("ctrl-enter", SendMail, Some(COMPOSE_FROM)),
        KeyBinding::new("tab", FocusNextField, Some(COMPOSE_FROM)),
        KeyBinding::new("shift-tab", FocusPrevField, Some(COMPOSE_FROM)),
        KeyBinding::new("escape", Escape, Some(COMPOSE_FROM)),
        // The shell handles it: the open compose, else the selected draft.
        KeyBinding::new("ctrl-shift-d", DiscardDraft, Some("TidemailCompose")),
        KeyBinding::new("ctrl-shift-d", DiscardDraft, c),
        KeyBinding::new("f7", NextMisspelling, Some("TidemailCompose")),
        KeyBinding::new("ctrl-shift-a", AttachFile, Some("TidemailCompose")),
        // The input binds it to "select to line start" (Shift+Home does too).
        KeyBinding::new("ctrl-shift-a", AttachFile, Some(COMPOSE_INPUT)),
        // Replaces the editor's code actions (same depth, registered later).
        KeyBinding::new("ctrl-.", SpellMenu, Some(COMPOSE_INPUT)),
        // Compose handles them in the body only (Markdown, ADR 0004).
        KeyBinding::new("ctrl-b", FormatBold, Some(COMPOSE_INPUT)),
        KeyBinding::new("ctrl-i", FormatItalic, Some(COMPOSE_INPUT)),
        // Autocomplete list open: these replace the field's keys and the
        // compose Tab (same depth, registered later).
        KeyBinding::new("down", SuggestNext, Some(SUGGEST_INPUT)),
        KeyBinding::new("up", SuggestPrev, Some(SUGGEST_INPUT)),
        KeyBinding::new("enter", SuggestAccept, Some(SUGGEST_INPUT)),
        KeyBinding::new("tab", SuggestAccept, Some(SUGGEST_INPUT)),
        KeyBinding::new("escape", SuggestClose, Some(SUGGEST_INPUT)),
    ]);
    // Not while a picker or Appearance is open: Appearance edits a copy of
    // the settings. "+" is its own key on some layouts, Shift+= on others.
    for context in [CONTEXT, SEARCH_CONTEXT] {
        let c = Some(context);
        cx.bind_keys([
            KeyBinding::new("ctrl-j", ToggleActivity, c),
            KeyBinding::new("ctrl-=", TextLarger, c),
            KeyBinding::new("ctrl-+", TextLarger, c),
            KeyBinding::new("ctrl-shift-=", TextLarger, c),
            KeyBinding::new("ctrl--", TextSmaller, c),
            KeyBinding::new("ctrl-0", TextReset, c),
        ]);
    }
}
