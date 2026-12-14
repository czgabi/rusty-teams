use gpui_kit::*;

pub const COMPOSER_KEY_CONTEXT: &str = "Composer";

actions!(
    composer,
    [
        ToggleBold,
        ToggleItalic,
        ToggleUnderline,
        ToggleStrike,
        ToggleSuperscript,
        ToggleSubscript,
        ToggleCode,
        EditLink,
        ScheduleSend,
        PastePlainText,
        InsertTableRowAbove,
        InsertTableRowBelow,
        InsertTableColumnLeft,
        InsertTableColumnRight,
        DeleteTableRow,
        DeleteTableColumn,
        DeleteTable,
        ToggleFormatBar,
        InsertTableLine,
        RemoveTableLine,
        SetParagraph,
        SetHeading1,
        SetHeading2,
        SetHeading3,
        ToggleCodeBlock,
        ToggleQuote,
        EditLastMessage
    ]
);

actions!(
    teams,
    [
        ReplyToHovered,
        OpenSwitcher,
        NewChat,
        ToggleCallMute,
        ShowContextMenu
    ]
);

/// Shift+F10 and the Menu key open the context menu of the selected chat or channel, or of the
/// newest message while the messages have focus. Text fields keep both keys.
pub const CONTEXT_MENU_KEYS: [&str; 2] = ["shift-f10", "menu"];
