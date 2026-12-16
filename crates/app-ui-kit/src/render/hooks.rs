use gpui_kit::*;

#[derive(Clone, Copy)]
pub struct RenderHooks {
    pub open_profile_link: fn(&str, Point<Pixels>, &mut App) -> bool,
    pub jump_to_quoted: fn(String, &mut App),
    pub open_forward_origin: fn(teams_core::ForwardOrigin, &mut App),
    pub inline_image: fn(&str, &App) -> Option<std::path::PathBuf>,
    pub open_link: fn(&str, &mut App),
    pub copy_link: fn(&str, &mut App),
}

impl Global for RenderHooks {}

pub fn open_profile_link(url: &str, position: Point<Pixels>, cx: &mut App) -> bool {
    match cx.try_global::<RenderHooks>().copied() {
        Some(hooks) => (hooks.open_profile_link)(url, position, cx),
        None => false,
    }
}

pub fn is_openable_link(url: &str) -> bool {
    app_base::open_link::is_openable_url(url)
}

pub fn open_link(url: &str, cx: &mut App) {
    if !is_openable_link(url) {
        return;
    }
    match cx.try_global::<RenderHooks>().copied() {
        Some(hooks) => (hooks.open_link)(url, cx),
        None => app_base::open_link::open_url(cx, url),
    }
}

/// A link drawn as an element (a link card, a link in a dialog) that its click opens: a middle
/// click opens it too, as a link in Teams. The middle press stays the element's, so it does not
/// start middle-click autoscroll, and the element opens only when it got the press too.
pub fn opens_on_middle_click<E: StatefulInteractiveElement>(element: E, url: String) -> E {
    element
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_aux_click(move |event, _, cx| {
            if event.is_middle_click() {
                cx.stop_propagation();
                open_link(&url, cx);
            }
        })
}

pub fn copy_link(url: &str, cx: &mut App) {
    let url = url.trim();
    match cx.try_global::<RenderHooks>().copied() {
        Some(hooks) => (hooks.copy_link)(url, cx),
        None => cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned())),
    }
}

pub fn jump_to_quoted(message_id: String, cx: &mut App) {
    if let Some(hooks) = cx.try_global::<RenderHooks>().copied() {
        (hooks.jump_to_quoted)(message_id, cx);
    }
}

pub fn open_forward_origin(origin: teams_core::ForwardOrigin, cx: &mut App) {
    if let Some(hooks) = cx.try_global::<RenderHooks>().copied() {
        (hooks.open_forward_origin)(origin, cx);
    }
}

pub fn inline_image(url: &str, cx: &App) -> Option<std::path::PathBuf> {
    let hooks = cx.try_global::<RenderHooks>().copied()?;
    (hooks.inline_image)(url, cx)
}

#[cfg(test)]
mod tests {
    use super::is_openable_link;

    #[test]
    fn only_web_mail_phone_and_teams_links_open() {
        assert!(is_openable_link("https://example.test/a"));
        assert!(is_openable_link(" HTTP://example.test"));
        assert!(is_openable_link("mailto:someone@example.test"));
        assert!(is_openable_link("msteams:/l/chat/0/0"));
        assert!(is_openable_link(
            "ms-word:ofe|u|https://example.test/a.docx"
        ));
        assert!(!is_openable_link("file:///etc/passwd"));
        assert!(!is_openable_link("search-ms:query=x"));
        assert!(!is_openable_link("javascript:alert(1)"));
        assert!(!is_openable_link("//example.test"));
    }
}
