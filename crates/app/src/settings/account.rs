use gpui_kit::*;
use teams_core::{
    ActivityAlert, ChatSettingChange, EnterKeyBehavior, MeetingChatNotifications, MessageDensity,
    NotificationPreset, UpArrowBehavior,
};

use super::rows::{Choice, control_row, select};
use crate::app_state::AppState;
use crate::i18n::tr;

/// An option of an account setting. The label is looked up when shown, so it follows the
/// UI language.
pub struct Labeled<T: 'static> {
    pub label: fn() -> String,
    pub value: T,
}

const fn option<T>(label: fn() -> String, value: T) -> Labeled<T> {
    Labeled { label, value }
}

pub const DENSITY: [Labeled<MessageDensity>; 2] = [
    option(|| tr("settings.chats.density_comfy"), MessageDensity::Comfy),
    option(
        || tr("settings.chats.density_compact"),
        MessageDensity::Compact,
    ),
];

pub const ENTER_KEY: [Labeled<EnterKeyBehavior>; 2] = [
    option(|| tr("settings.chats.enter_send"), EnterKeyBehavior::Send),
    option(
        || tr("settings.chats.enter_new_line"),
        EnterKeyBehavior::NewLine,
    ),
];

pub const UP_ARROW: [Labeled<UpArrowBehavior>; 3] = [
    option(
        || tr("settings.general.up_arrow_focus_list"),
        UpArrowBehavior::NavigateToMessages,
    ),
    option(
        || tr("settings.general.up_arrow_edit_last"),
        UpArrowBehavior::EditLastMessage,
    ),
    option(
        || tr("settings.general.up_arrow_stay"),
        UpArrowBehavior::StayInCompose,
    ),
];

pub const PRESETS: [Labeled<NotificationPreset>; 3] = [
    option(
        || tr("settings.notifications.preset_all"),
        NotificationPreset::AllActivity,
    ),
    option(
        || tr("settings.notifications.preset_mentions"),
        NotificationPreset::MentionsAndReplies,
    ),
    option(
        || tr("settings.notifications.preset_custom"),
        NotificationPreset::Customised,
    ),
];

pub const CHAT_MESSAGES: [Labeled<ActivityAlert>; 2] = [
    option(
        || tr("settings.notifications.banner"),
        ActivityAlert::OnlyBanner,
    ),
    option(|| tr("sidebar.notify_off"), ActivityAlert::Off),
];

pub const MENTIONS: [Labeled<ActivityAlert>; 2] = [
    option(
        || tr("settings.notifications.activity_and_banner"),
        ActivityAlert::BannerAndFeed,
    ),
    option(
        || tr("settings.notifications.activity_only"),
        ActivityAlert::OnlyFeed,
    ),
];

pub const ACTIVITY_OR_OFF: [Labeled<ActivityAlert>; 3] = [
    option(
        || tr("settings.notifications.activity_and_banner"),
        ActivityAlert::BannerAndFeed,
    ),
    option(
        || tr("settings.notifications.activity_only"),
        ActivityAlert::OnlyFeed,
    ),
    option(|| tr("sidebar.notify_off"), ActivityAlert::Off),
];

pub const MEETING_CHATS: [Labeled<MeetingChatNotifications>; 3] = [
    option(
        || tr("settings.notifications.meeting_mute"),
        MeetingChatNotifications::Mute,
    ),
    option(
        || tr("settings.notifications.meeting_unmute"),
        MeetingChatNotifications::Unmute,
    ),
    option(
        || tr("settings.notifications.meeting_mute_until_join"),
        MeetingChatNotifications::MuteUntilJoin,
    ),
];

pub fn preset_detail(preset: NotificationPreset) -> String {
    match preset {
        NotificationPreset::AllActivity => tr("settings.notifications.preset_all_detail"),
        NotificationPreset::MentionsAndReplies => {
            tr("settings.notifications.preset_mentions_detail")
        }
        NotificationPreset::Customised => tr("settings.notifications.preset_custom_detail"),
    }
}

pub fn meeting_chats_detail(setting: MeetingChatNotifications) -> String {
    match setting {
        MeetingChatNotifications::Mute => tr("settings.notifications.meeting_mute_detail"),
        MeetingChatNotifications::Unmute => tr("settings.notifications.meeting_unmute_detail"),
        MeetingChatNotifications::MuteUntilJoin => {
            tr("settings.notifications.meeting_mute_until_join_detail")
        }
    }
}

pub fn label_of<T: PartialEq + Copy>(options: &[Labeled<T>], current: T) -> String {
    options
        .iter()
        .find(|option| option.value == current)
        .map(|option| (option.label)())
        .unwrap_or_default()
}

pub fn account_select<T: PartialEq + Copy + 'static>(
    app: &Entity<AppState>,
    (id, title, detail): (
        &'static str,
        impl Into<SharedString>,
        impl Into<SharedString>,
    ),
    options: &'static [Labeled<T>],
    current: T,
    change: fn(T) -> ChatSettingChange,
) -> Div {
    let choices = options
        .iter()
        .map(|option| {
            let (app, value) = (app.clone(), option.value);
            Choice::new((option.label)(), value == current, move |cx| {
                app.update(cx, |state, cx| state.save_chat_setting(change(value), cx))
            })
        })
        .collect();
    control_row(
        title,
        detail,
        select(id, label_of(options, current), false, choices),
    )
}

#[cfg(test)]
mod tests {
    use teams_core::{ActivityAlert, MeetingChatNotifications, MessageDensity, UpArrowBehavior};

    use super::{CHAT_MESSAGES, DENSITY, MEETING_CHATS, MENTIONS, UP_ARROW, label_of};

    #[test]
    fn every_value_has_a_teams_label() {
        let _guard = crate::i18n::locale_test_lock();
        app_base::ui_locale::apply_locale("en");
        assert_eq!(label_of(&DENSITY, MessageDensity::Compact), "Compact");
        assert_eq!(
            label_of(&UP_ARROW, UpArrowBehavior::default()),
            "Edit last message"
        );
        assert_eq!(
            label_of(&MEETING_CHATS, MeetingChatNotifications::default()),
            "Mute until I join or send a message"
        );
        assert_eq!(
            label_of(&CHAT_MESSAGES, ActivityAlert::OnlyBanner),
            "Show in banner"
        );
        assert_eq!(label_of(&MENTIONS, ActivityAlert::Off), "");
    }
}
