mod about;
mod account;
mod appearance;
mod caldav_form;
mod calendar;
mod calls;
mod chats;
mod color_editor;
mod devices;
mod dialog;
mod general;
mod google_client_form;
mod help;
mod mcp;
mod nav;
mod notifications;
mod regional;
mod rows;
mod saved_themes;

#[cfg(test)]
pub use color_editor::{
    EDITOR_TAG as COLOR_EDITOR_TAG, FIRST_PICKER_TAG, TOGGLE_TAG as COLOR_TOGGLE_TAG,
};
#[cfg(test)]
pub use dialog::metrics;
pub use dialog::{SettingsDialog, SettingsDialogEvent};
#[cfg(test)]
pub use nav::{item_selector, label, label_selector};
pub(crate) use rows::{select_selector, switch};
