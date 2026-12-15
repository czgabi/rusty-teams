use gpui_kit::component::input::Enter;
use gpui_kit::*;

use crate::i18n::tr;

use super::actions::{
    COMPOSER_KEY_CONTEXT as COMPOSER_CONTEXT, EditLastMessage, EditLink, InsertTableLine, NewChat,
    OpenSwitcher, PastePlainText, RemoveTableLine, ReplyToHovered, ScheduleSend, SetHeading1,
    SetHeading2, SetHeading3, SetParagraph, ToggleBold, ToggleCallMute, ToggleCode,
    ToggleCodeBlock, ToggleFormatBar, ToggleItalic, ToggleQuote, ToggleStrike, ToggleSubscript,
    ToggleSuperscript, ToggleUnderline,
};

const TEXT_FIELD_CONTEXT: &str = "Input";
const OUTSIDE_COMPOSER_CONTEXT: &str = "!Composer";
const OUTSIDE_TEXT_FIELD_CONTEXT: &str = "!Input && !Composer";
const ALTERNATE_KEYS: &[(&str, &str)] = &[
    ("Zoom in on shared content", "alt-shift-+"),
    ("Insert column or row", "ctrl-alt-+"),
    ("Zoom in", "ctrl-+"),
    ("Zoom in", "ctrl-shift-="),
    ("Zoom in", "ctrl-shift-+"),
    ("Zoom out", "ctrl-_"),
    ("Zoom out", "ctrl-shift--"),
];

actions!(
    teams,
    [
        OpenActivity,
        OpenChatsTab,
        OpenChannelsTab,
        OpenSaved,
        OpenCalendar,
        OpenCallsTab,
        OpenAgents,
        OpenChatFilter,
        PopOutSelectedChat,
        FindInChat,
        FilterUnreadChats,
        FilterNonMeetingChats,
        FilterMeetingChats,
        FilterMutedChats,
        ClearChatFilters,
        PreviousConversation,
        NextConversation,
        JumpToLastReadOrNewest,
        GoToComposeBox,
        ReplyToLastMessage,
        PreviousUnreadConversation,
        NextUnreadConversation,
        SetPresenceAvailable,
        SetPresenceBusy,
        SetPresenceDoNotDisturb,
        SetPresenceBeRightBack,
        SetPresenceAway,
        AcceptAudioCall,
        ToggleBackgroundBlur,
        ToggleLiveCaptions,
        AcceptCall,
        DeclineCall,
        JoinMeetingFromToast,
        HangUpCall,
        ToggleCallCamera,
        ToggleCallShare,
        ToggleCallHand,
        OpenLobbyList,
        StartAudioCall,
        StartVideoCall,
        ToggleCallFullscreen,
        PushToTalk,
        ZoomShareIn,
        ZoomShareOut,
        ZoomShareReset,
        ShowShortcuts,
        OpenSettings,
        ZoomIn,
        ZoomOut,
        ZoomReset
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    General,
    Navigation,
    Composer,
    Calls,
}

impl Group {
    pub const ALL: [Group; 4] = [
        Group::General,
        Group::Navigation,
        Group::Composer,
        Group::Calls,
    ];

    pub fn title(self) -> String {
        match self {
            Group::General => tr("shortcuts.group.general"),
            Group::Navigation => tr("shortcuts.group.navigation"),
            Group::Composer => tr("shortcuts.group.composer"),
            Group::Calls => tr("shortcuts.group.calls"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    OutsideComposer,
    GlobalOverTextFields,
    OutsideTextFields,
    Composer,
}

pub struct Shortcut {
    pub group: Group,
    /// Stable English name used to look shortcuts up; `text()` is what the user sees.
    pub label: &'static str,
    pub keys: &'static str,
    pub mac_keys: Option<&'static str>,
    pub scope: Scope,
    text: fn() -> String,
    bind: fn(&str, Option<&str>) -> KeyBinding,
}

macro_rules! shortcut {
    ($group:ident, $scope:ident, $label:expr, $keys:expr, $mac_keys:expr, $action:expr, $text:expr) => {
        Shortcut {
            group: Group::$group,
            label: $label,
            keys: $keys,
            mac_keys: $mac_keys,
            scope: Scope::$scope,
            text: $text,
            bind: |keys, context| KeyBinding::new(keys, $action, context),
        }
    };
}

#[rustfmt::skip]
pub const SHORTCUTS: &[Shortcut] = &[
    shortcut!(General, OutsideComposer, "Search and switch chats", "ctrl-k", Some("cmd-k"), OpenSwitcher, || tr("shortcuts.action.search_switch_chats")),
    shortcut!(General, Global, "New chat", "ctrl-n", Some("cmd-n"), NewChat, || tr("sidebar.new_chat")),
    shortcut!(General, OutsideTextFields, "Pop out selected chat", "ctrl-enter", Some("cmd-enter"), PopOutSelectedChat, || tr("shortcuts.action.pop_out_chat")),
    shortcut!(General, GlobalOverTextFields, "Keyboard shortcuts", "ctrl-.", Some("cmd-."), ShowShortcuts, || tr("shortcuts.title")),
    shortcut!(General, GlobalOverTextFields, "Settings", "ctrl-,", Some("cmd-,"), OpenSettings, || tr("common.settings")),
    shortcut!(General, OutsideComposer, "Zoom in", "ctrl-=", Some("cmd-="), ZoomIn, || tr("shortcuts.action.zoom_in")),
    shortcut!(General, GlobalOverTextFields, "Zoom out", "ctrl--", Some("cmd--"), ZoomOut, || tr("shortcuts.action.zoom_out")),
    shortcut!(General, GlobalOverTextFields, "Reset zoom level", "ctrl-0", Some("cmd-0"), ZoomReset, || tr("shortcuts.action.zoom_reset")),
    shortcut!(General, Global, "Set presence status to Available", "alt-shift-q", None, SetPresenceAvailable, || tr("shortcuts.action.presence_available")),
    shortcut!(General, Global, "Set presence status to Busy", "alt-shift-y", None, SetPresenceBusy, || tr("shortcuts.action.presence_busy")),
    shortcut!(General, Global, "Set presence status to Do Not Disturb", "alt-shift-u", None, SetPresenceDoNotDisturb, || tr("shortcuts.action.presence_dnd")),
    shortcut!(General, Global, "Set presence status to Be Right Back", "alt-shift-k", None, SetPresenceBeRightBack, || tr("shortcuts.action.presence_brb")),
    shortcut!(General, Global, "Set presence status to Away", "alt-shift-w", None, SetPresenceAway, || tr("shortcuts.action.presence_away")),
    shortcut!(Navigation, GlobalOverTextFields, "Open Activity", "ctrl-1", Some("cmd-1"), OpenActivity, || tr("shortcuts.action.open_activity")),
    shortcut!(Navigation, GlobalOverTextFields, "Show Chats", "ctrl-2", Some("cmd-2"), OpenChatsTab, || tr("shortcuts.action.show_chats")),
    shortcut!(Navigation, GlobalOverTextFields, "Show Channels", "ctrl-3", Some("cmd-3"), OpenChannelsTab, || tr("shortcuts.action.show_channels")),
    shortcut!(Navigation, GlobalOverTextFields, "Open Saved", "ctrl-4", Some("cmd-4"), OpenSaved, || tr("shortcuts.action.open_saved")),
    shortcut!(Navigation, GlobalOverTextFields, "Open Calendar", "ctrl-shift-4", Some("cmd-shift-4"), OpenCalendar, || tr("shortcuts.action.open_calendar")),
    shortcut!(Navigation, GlobalOverTextFields, "Show Calls", "ctrl-5", Some("cmd-5"), OpenCallsTab, || tr("shortcuts.action.show_calls")),
    shortcut!(Navigation, GlobalOverTextFields, "Open Agents", "ctrl-6", Some("cmd-6"), OpenAgents, || tr("shortcuts.action.open_agents")),
    shortcut!(Navigation, GlobalOverTextFields, "Previous chat or channel", "alt-up", None, PreviousConversation, || tr("shortcuts.action.previous_conversation")),
    shortcut!(Navigation, GlobalOverTextFields, "Next chat or channel", "alt-down", None, NextConversation, || tr("shortcuts.action.next_conversation")),
    shortcut!(Navigation, GlobalOverTextFields, "Go to previous unread conversation", "ctrl-alt-up", None, PreviousUnreadConversation, || tr("shortcuts.action.previous_unread")),
    shortcut!(Navigation, GlobalOverTextFields, "Go to next unread conversation", "ctrl-alt-down", None, NextUnreadConversation, || tr("shortcuts.action.next_unread")),
    shortcut!(Navigation, GlobalOverTextFields, "Go to a specific chat or channel", "ctrl-g", Some("cmd-g"), OpenSwitcher, || tr("shortcuts.action.go_to_conversation")),
    shortcut!(Navigation, Global, "Go to compose box", "ctrl-r", Some("cmd-r"), GoToComposeBox, || tr("shortcuts.action.go_to_compose")),
    shortcut!(Navigation, GlobalOverTextFields, "Open filter", "ctrl-shift-f", Some("cmd-shift-f"), OpenChatFilter, || tr("shortcuts.action.open_filter")),
    shortcut!(Navigation, OutsideTextFields, "Filter chat list by unread chats only", "ctrl-alt-u", None, FilterUnreadChats, || tr("shortcuts.action.filter_unread")),
    shortcut!(Navigation, OutsideTextFields, "Filter chat list by chats only", "ctrl-alt-c", None, FilterNonMeetingChats, || tr("shortcuts.action.filter_chats")),
    shortcut!(Navigation, OutsideTextFields, "Filter chat list by meeting chats only", "ctrl-alt-b", None, FilterMeetingChats, || tr("shortcuts.action.filter_meetings")),
    shortcut!(Navigation, OutsideTextFields, "Filter chat list by muted chats only", "ctrl-alt-q", None, FilterMutedChats, || tr("shortcuts.action.filter_muted")),
    shortcut!(Navigation, OutsideTextFields, "Remove all filters in the chat list", "ctrl-alt-z", None, ClearChatFilters, || tr("shortcuts.action.clear_filters")),
    shortcut!(Composer, GlobalOverTextFields, "Find in chat", "ctrl-f", Some("cmd-f"), FindInChat, || tr("shortcuts.action.find_in_chat")),
    shortcut!(Composer, Global, "Reply to the message under the pointer", "alt-r", None, ReplyToHovered, || tr("shortcuts.action.reply_hovered")),
    shortcut!(Composer, Global, "Reply to the last message", "alt-shift-r", None, ReplyToLastMessage, || tr("shortcuts.action.reply_last")),
    shortcut!(Composer, Composer, "Edit last message", "ctrl-up", Some("cmd-up"), EditLastMessage, || tr("shortcuts.action.edit_last")),
    shortcut!(Composer, Global, "Jump to last read or newest message", "ctrl-j", Some("cmd-j"), JumpToLastReadOrNewest, || tr("shortcuts.action.jump_last_read")),
    shortcut!(Composer, Composer, "Bold", "ctrl-b", Some("cmd-b"), ToggleBold, || tr("shortcuts.action.bold")),
    shortcut!(Composer, Composer, "Italic", "ctrl-i", Some("cmd-i"), ToggleItalic, || tr("shortcuts.action.italic")),
    shortcut!(Composer, Composer, "Underline", "ctrl-u", Some("cmd-u"), ToggleUnderline, || tr("shortcuts.action.underline")),
    shortcut!(Composer, Composer, "Expand compose box", "ctrl-shift-x", Some("cmd-shift-x"), ToggleFormatBar, || tr("shortcuts.action.expand_compose")),
    shortcut!(Composer, Composer, "Send (expanded compose box)", "ctrl-enter", Some("cmd-enter"), Enter { secondary: true, shift: false }, || tr("shortcuts.action.send_expanded")),
    shortcut!(Composer, Composer, "Strikethrough", "ctrl-alt-x", None, ToggleStrike, || tr("shortcuts.action.strikethrough")),
    shortcut!(Composer, Composer, "Superscript", "ctrl-shift-=", None, ToggleSuperscript, || tr("shortcuts.action.superscript")),
    shortcut!(Composer, Composer, "Subscript", "ctrl-=", None, ToggleSubscript, || tr("shortcuts.action.subscript")),
    shortcut!(Composer, Composer, "Code", "ctrl-shift-c", None, ToggleCode, || tr("shortcuts.action.code")),
    shortcut!(Composer, Composer, "Insert link", "ctrl-k", Some("cmd-k"), EditLink, || tr("shortcuts.action.insert_link")),
    shortcut!(Composer, Composer, "Paste as plain text", "ctrl-shift-v", Some("cmd-shift-v"), PastePlainText, || tr("shortcuts.action.paste_plain")),
    shortcut!(Composer, Composer, "Schedule send", "ctrl-shift-enter", None, ScheduleSend, || tr("shortcuts.action.schedule_send")),
    shortcut!(Composer, Composer, "Insert column or row", "ctrl-alt-=", None, InsertTableLine, || tr("shortcuts.action.insert_table_line")),
    shortcut!(Composer, Composer, "Delete column, row, or table", "ctrl-alt--", None, RemoveTableLine, || tr("shortcuts.action.remove_table_line")),
    shortcut!(Composer, Composer, "Code block", "ctrl-shift-b", None, ToggleCodeBlock, || tr("shortcuts.action.code_block")),
    shortcut!(Composer, Composer, "Quote", "ctrl-alt-4", None, ToggleQuote, || tr("shortcuts.action.quote")),
    shortcut!(Composer, Composer, "Heading 1", "ctrl-alt-1", None, SetHeading1, || tr("shortcuts.action.heading_1")),
    shortcut!(Composer, Composer, "Heading 2", "ctrl-alt-2", None, SetHeading2, || tr("shortcuts.action.heading_2")),
    shortcut!(Composer, Composer, "Heading 3", "ctrl-alt-3", None, SetHeading3, || tr("shortcuts.action.heading_3")),
    shortcut!(Composer, Composer, "Paragraph", "ctrl-alt-p", None, SetParagraph, || tr("shortcuts.action.paragraph")),
    shortcut!(Calls, GlobalOverTextFields, "Accept video call", "ctrl-shift-a", Some("cmd-shift-a"), AcceptCall, || tr("shortcuts.action.accept_video")),
    shortcut!(Calls, GlobalOverTextFields, "Accept audio call", "ctrl-shift-s", Some("cmd-shift-s"), AcceptAudioCall, || tr("shortcuts.action.accept_audio")),
    shortcut!(Calls, GlobalOverTextFields, "Decline call", "ctrl-shift-d", Some("cmd-shift-d"), DeclineCall, || tr("shortcuts.action.decline_call")),
    shortcut!(Calls, GlobalOverTextFields, "Join the meeting from its reminder", "ctrl-shift-j", Some("cmd-shift-j"), JoinMeetingFromToast, || tr("shortcuts.action.join_from_reminder")),
    shortcut!(Calls, GlobalOverTextFields, "Hang up or leave", "ctrl-shift-h", Some("cmd-shift-h"), HangUpCall, || tr("shortcuts.action.hang_up")),
    shortcut!(Calls, GlobalOverTextFields, "Mute or unmute", "ctrl-shift-m", None, ToggleCallMute, || tr("shortcuts.action.mute")),
    shortcut!(Calls, GlobalOverTextFields, "Turn camera on or off", "ctrl-shift-o", Some("cmd-shift-o"), ToggleCallCamera, || tr("shortcuts.action.camera")),
    shortcut!(Calls, GlobalOverTextFields, "Open the share menu or stop sharing", "ctrl-shift-e", Some("cmd-shift-e"), ToggleCallShare, || tr("shortcuts.action.share")),
    shortcut!(Calls, GlobalOverTextFields, "Raise or lower hand", "ctrl-shift-k", Some("cmd-shift-k"), ToggleCallHand, || tr("shortcuts.action.hand")),
    shortcut!(Calls, GlobalOverTextFields, "Toggle background blur", "ctrl-shift-p", Some("cmd-shift-p"), ToggleBackgroundBlur, || tr("shortcuts.action.background_blur")),
    shortcut!(Calls, GlobalOverTextFields, "Toggle live captions", "alt-shift-c", None, ToggleLiveCaptions, || tr("shortcuts.action.live_captions")),
    shortcut!(Calls, GlobalOverTextFields, "Open the lobby list", "ctrl-shift-y", Some("cmd-shift-y"), OpenLobbyList, || tr("shortcuts.action.lobby")),
    shortcut!(Calls, GlobalOverTextFields, "Start an audio call in this chat", "alt-shift-a", None, StartAudioCall, || tr("shortcuts.action.start_audio")),
    shortcut!(Calls, GlobalOverTextFields, "Start a video call in this chat", "alt-shift-v", None, StartVideoCall, || tr("shortcuts.action.start_video")),
    shortcut!(Calls, GlobalOverTextFields, "Full screen", "f11", None, ToggleCallFullscreen, || tr("shortcuts.action.full_screen")),
    shortcut!(Calls, GlobalOverTextFields, "Zoom in on shared content", "alt-shift-=", None, ZoomShareIn, || tr("shortcuts.action.share_zoom_in")),
    shortcut!(Calls, GlobalOverTextFields, "Zoom out on shared content", "alt-shift--", None, ZoomShareOut, || tr("shortcuts.action.share_zoom_out")),
    shortcut!(Calls, GlobalOverTextFields, "Reset zoom on shared content", "alt-shift-0", None, ZoomShareReset, || tr("shortcuts.action.share_zoom_reset")),
    shortcut!(Calls, OutsideTextFields, "Hold to talk while muted", "ctrl-space", None, PushToTalk, || tr("shortcuts.action.push_to_talk")),
];

impl Shortcut {
    /// The description shown in the shortcuts dialog, in the app language.
    pub fn text(&self) -> String {
        (self.text)()
    }

    pub fn keys_for_platform(&self) -> &'static str {
        match self.mac_keys {
            Some(mac_keys) if cfg!(target_os = "macos") => mac_keys,
            _ => self.keys,
        }
    }

    pub fn display_keys(&self) -> String {
        display_keys(self.keys_for_platform())
    }

    fn bindings(&self) -> Vec<KeyBinding> {
        let contexts: &[Option<&str>] = match self.scope {
            Scope::Global => &[None],
            Scope::OutsideComposer => &[Some(OUTSIDE_COMPOSER_CONTEXT)],
            Scope::GlobalOverTextFields => &[None, Some(TEXT_FIELD_CONTEXT)],
            Scope::OutsideTextFields => &[Some(OUTSIDE_TEXT_FIELD_CONTEXT)],
            Scope::Composer => &[Some(COMPOSER_CONTEXT)],
        };
        let mut keys = vec![self.keys];
        keys.extend(
            ALTERNATE_KEYS
                .iter()
                .filter(|(label, _)| *label == self.label)
                .map(|(_, alternate)| *alternate),
        );
        keys.extend(self.mac_keys.filter(|_| cfg!(target_os = "macos")));
        keys.iter()
            .flat_map(|keys| contexts.iter().map(|context| (self.bind)(keys, *context)))
            .collect()
    }
}

pub fn keys_for_label(label: &str) -> Option<String> {
    SHORTCUTS
        .iter()
        .find(|shortcut| shortcut.label == label)
        .map(Shortcut::display_keys)
}

pub fn display_keys(keys: &str) -> String {
    let (modifiers, key) = match keys.strip_suffix("--") {
        Some(modifiers) => (modifiers, "-"),
        None => keys.rsplit_once('-').unwrap_or(("", keys)),
    };
    modifiers
        .split('-')
        .filter(|part| !part.is_empty())
        .chain([key])
        .map(|part| match part {
            "ctrl" => "Ctrl".to_owned(),
            "cmd" => "Cmd".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "up" => "Up".to_owned(),
            "down" => "Down".to_owned(),
            "enter" => "Enter".to_owned(),
            "space" => "Space".to_owned(),
            "=" => "Plus".to_owned(),
            "-" => "Minus".to_owned(),
            other => other.to_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn bind_scopes(cx: &mut App, scopes: &[Scope]) {
    cx.bind_keys(
        SHORTCUTS
            .iter()
            .filter(|shortcut| scopes.contains(&shortcut.scope))
            .flat_map(Shortcut::bindings),
    );
}

pub fn shortcuts_in(group: Group) -> impl Iterator<Item = &'static Shortcut> {
    SHORTCUTS
        .iter()
        .filter(move |shortcut| shortcut.group == group)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui_kit::{KeyContext, Keystroke, TestAppContext};

    use super::{Group, SHORTCUTS, Scope, Shortcut, display_keys, shortcuts_in};
    use crate::views::shell::bind_keys;

    fn bound_action(cx: &mut TestAppContext, keys: &str, contexts: &[&str]) -> Option<String> {
        let stack: Vec<KeyContext> = contexts
            .iter()
            .map(|context| KeyContext::parse(context).unwrap())
            .collect();
        let keystroke = Keystroke::parse(keys).unwrap();
        cx.update(|cx| {
            let keymap = cx.key_bindings();
            let (bindings, _) = keymap.borrow().bindings_for_input(&[keystroke], &stack);
            bindings
                .first()
                .map(|binding| binding.action().name().to_owned())
        })
    }

    fn registered(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(bind_keys);
    }

    fn action_name(shortcut: &Shortcut) -> String {
        shortcut.bindings()[0].action().name().to_owned()
    }

    #[gpui_kit::test]
    fn every_listed_shortcut_resolves_to_its_action(cx: &mut TestAppContext) {
        registered(cx);
        for shortcut in SHORTCUTS {
            let contexts: &[&str] = match shortcut.scope {
                Scope::Global | Scope::OutsideComposer => &["AppShell"],
                Scope::GlobalOverTextFields | Scope::OutsideTextFields => &["AppShell"],
                Scope::Composer => &["AppShell", "Composer"],
            };
            assert_eq!(
                bound_action(cx, shortcut.keys, contexts),
                Some(action_name(shortcut)),
                "{} ({})",
                shortcut.label,
                shortcut.keys
            );
        }
    }

    #[gpui_kit::test]
    fn global_shortcuts_survive_typing_in_the_composer(cx: &mut TestAppContext) {
        registered(cx);
        for shortcut in SHORTCUTS
            .iter()
            .filter(|shortcut| shortcut.scope == Scope::GlobalOverTextFields)
        {
            assert_eq!(
                bound_action(cx, shortcut.keys, &["AppShell", "Composer", "Input"]),
                Some(action_name(shortcut)),
                "{} ({})",
                shortcut.label,
                shortcut.keys
            );
        }
    }

    #[gpui_kit::test]
    fn push_to_talk_is_not_bound_while_typing_in_a_text_field(cx: &mut TestAppContext) {
        registered(cx);
        assert!(bound_action(cx, "ctrl-space", &["AppShell"]).is_some());
        assert_eq!(
            bound_action(cx, "ctrl-space", &["AppShell", "Composer", "Input"]),
            None
        );
    }

    #[gpui_kit::test]
    fn composer_link_shortcut_still_beats_the_switcher_while_typing(cx: &mut TestAppContext) {
        registered(cx);
        let typing = ["AppShell", "Composer", "Input"];
        assert_eq!(
            bound_action(cx, "ctrl-k", &typing),
            Some(action_name(
                SHORTCUTS
                    .iter()
                    .find(|shortcut| shortcut.label == "Insert link")
                    .unwrap()
            ))
        );
        assert_eq!(
            bound_action(cx, "ctrl-k", &["AppShell"]),
            Some(action_name(
                SHORTCUTS
                    .iter()
                    .find(|shortcut| shortcut.label == "Search and switch chats")
                    .unwrap()
            ))
        );
    }

    #[test]
    fn no_two_shortcuts_share_keys_in_the_same_scope() {
        let mut seen = HashSet::new();
        for shortcut in SHORTCUTS {
            let scope = matches!(shortcut.scope, Scope::Composer);
            assert!(seen.insert((shortcut.keys, scope)), "{}", shortcut.keys);
        }
    }

    #[gpui_kit::test]
    fn teams_message_presence_and_call_keys_resolve(cx: &mut TestAppContext) {
        registered(cx);
        let action_of = |label: &str| {
            action_name(
                SHORTCUTS
                    .iter()
                    .find(|shortcut| shortcut.label == label)
                    .unwrap(),
            )
        };
        let typing = ["AppShell", "Composer", "Input"];
        for (keys, label) in [
            ("ctrl-r", "Go to compose box"),
            ("alt-shift-r", "Reply to the last message"),
            ("ctrl-up", "Edit last message"),
            ("ctrl-alt-up", "Go to previous unread conversation"),
            ("ctrl-alt-down", "Go to next unread conversation"),
            ("ctrl-g", "Go to a specific chat or channel"),
            ("alt-shift-q", "Set presence status to Available"),
            ("alt-shift-y", "Set presence status to Busy"),
            ("alt-shift-u", "Set presence status to Do Not Disturb"),
            ("alt-shift-k", "Set presence status to Be Right Back"),
            ("alt-shift-w", "Set presence status to Away"),
            ("ctrl-shift-a", "Accept video call"),
            ("ctrl-shift-s", "Accept audio call"),
            ("ctrl-shift-p", "Toggle background blur"),
            ("alt-shift-c", "Toggle live captions"),
        ] {
            assert_eq!(
                bound_action(cx, keys, &typing),
                Some(action_of(label)),
                "{keys}"
            );
        }
    }

    #[test]
    fn every_group_lists_shortcuts_and_keys_read_like_teams() {
        for group in Group::ALL {
            assert!(shortcuts_in(group).next().is_some(), "{group:?}");
        }
        assert_eq!(display_keys("ctrl-shift-a"), "Ctrl+Shift+A");
        assert_eq!(display_keys("alt-up"), "Alt+Up");
        assert_eq!(display_keys("ctrl-."), "Ctrl+.");
        assert_eq!(display_keys("ctrl-space"), "Ctrl+Space");
        assert_eq!(display_keys("alt-shift-="), "Alt+Shift+Plus");
        assert_eq!(display_keys("alt-shift--"), "Alt+Shift+Minus");
        assert_eq!(display_keys("alt-shift-0"), "Alt+Shift+0");
        assert_eq!(display_keys("ctrl-alt--"), "Ctrl+Alt+Minus");
    }

    #[gpui_kit::test]
    fn zoom_keys_match_teams_and_leave_the_composer_subscript_alone(cx: &mut TestAppContext) {
        registered(cx);
        let action_of = |label: &str| {
            action_name(
                SHORTCUTS
                    .iter()
                    .find(|shortcut| shortcut.label == label)
                    .unwrap(),
            )
        };
        for (keys, label) in [
            ("ctrl-=", "Zoom in"),
            ("ctrl-+", "Zoom in"),
            ("ctrl-shift-=", "Zoom in"),
            ("ctrl--", "Zoom out"),
            ("ctrl-_", "Zoom out"),
            ("ctrl-0", "Reset zoom level"),
        ] {
            assert_eq!(
                bound_action(cx, keys, &["AppShell"]),
                Some(action_of(label)),
                "{keys}"
            );
        }
        let typing = ["AppShell", "Composer", "Input"];
        assert_eq!(
            bound_action(cx, "ctrl-=", &typing),
            Some(action_of("Subscript"))
        );
        assert_eq!(
            bound_action(cx, "ctrl--", &typing),
            Some(action_of("Zoom out"))
        );
        assert_eq!(display_keys("ctrl-="), "Ctrl+Plus");
    }

    #[gpui_kit::test]
    fn composer_format_and_table_keys_match_teams(cx: &mut TestAppContext) {
        registered(cx);
        let typing = ["AppShell", "Composer", "Input"];
        let action_of = |label: &str| {
            action_name(
                SHORTCUTS
                    .iter()
                    .find(|shortcut| shortcut.label == label)
                    .unwrap(),
            )
        };
        for (keys, label) in [
            ("ctrl-shift-x", "Expand compose box"),
            ("ctrl-enter", "Send (expanded compose box)"),
            ("ctrl-alt-x", "Strikethrough"),
            ("ctrl-alt-=", "Insert column or row"),
            ("ctrl-alt-+", "Insert column or row"),
            ("ctrl-alt--", "Delete column, row, or table"),
            ("ctrl-shift-b", "Code block"),
            ("ctrl-alt-4", "Quote"),
            ("ctrl-alt-1", "Heading 1"),
            ("ctrl-alt-3", "Heading 3"),
            ("ctrl-alt-p", "Paragraph"),
        ] {
            assert_eq!(
                bound_action(cx, keys, &typing),
                Some(action_of(label)),
                "{keys}"
            );
        }
    }
}
