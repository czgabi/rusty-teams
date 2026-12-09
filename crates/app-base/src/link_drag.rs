//! Hands a link to another app by drag and drop, as a URL the way a browser offers one.

use gpui_kit::{Pixels, Point, px};

/// Schemes another app may get by drag. Everything else a click may open (tel:, msteams:,
/// Office and OneNote handlers) stays in the app: a drop would hand it to whatever handler
/// the target picks, and a UNC or file path dropped on Explorer would make it reach out.
const DRAGGABLE_SCHEMES: [&str; 3] = ["https", "http", "mailto"];

/// The URL a link is dragged out as, or `None` when it must not leave the app.
pub fn draggable_url(raw: &str) -> Option<String> {
    let url = crate::open_link::openable_url(raw)?;
    let scheme = url.split_once(':')?.0;
    DRAGGABLE_SCHEMES.contains(&scheme).then_some(url)
}

/// The URL as null-terminated UTF-16, for `CF_UNICODETEXT` and `UniformResourceLocatorW`.
#[cfg(any(windows, test))]
fn wide_bytes(url: &str) -> Vec<u8> {
    url.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The URL as null-terminated ANSI for `UniformResourceLocator`. A [`draggable_url`] is the
/// url crate's serialization, which is ASCII (percent-encoded, punycode hosts).
#[cfg(any(windows, test))]
fn ansi_bytes(url: &str) -> Vec<u8> {
    url.bytes().chain([0]).collect()
}

/// Whether the pointer moved from a press at `origin` to `position` (logical pixels) by more
/// than the system drag distance `rect` (physical pixels either side, see `drag_rect`) on
/// either axis, at `scale` physical pixels per logical one. A release before that is a click.
pub fn past_drag_distance(
    origin: Point<Pixels>,
    position: Point<Pixels>,
    rect: (i32, i32),
    scale: f32,
) -> bool {
    let moved = |from: Pixels, to: Pixels| ((to - from) / px(1.)).abs() * scale;
    moved(origin.x, position.x) > rect.0 as f32 || moved(origin.y, position.y) > rect.1 as f32
}

#[cfg(windows)]
pub use windows_drag::{cursor_position, drag_rect, drag_url, left_button_down};

#[cfg(windows)]
mod windows_drag {
    use std::mem::ManuallyDrop;

    use gpui_kit::{Pixels, Point, Window, point, px};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, POINT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    };
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_LINK, IDropSource,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetActiveWindow, GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
    };
    use windows::Win32::UI::Shell::{SHCreateDataObject, SHDoDragDrop};
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetCursorPos, GetSystemMetrics, SM_CXDRAG, SM_CYDRAG, SM_SWAPBUTTON,
        WindowFromPoint,
    };
    use windows::core::{Owned, PCWSTR, Result, w};

    /// How far, in physical pixels, the pointer may move either side of a press before it
    /// becomes a drag (the user's system setting).
    pub fn drag_rect() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) }
    }

    /// Whether the left button is physically down now, even when its release is still queued.
    /// `GetAsyncKeyState` reads the physical buttons: with swapped buttons the left (primary)
    /// one is `VK_RBUTTON`.
    pub fn left_button_down() -> bool {
        let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        unsafe { GetAsyncKeyState(i32::from(button.0)) < 0 }
    }

    /// Where the pointer is now, in `window`'s logical coordinates, or `None` when it is not
    /// over `window` (another window, or one on top of it, is under the pointer).
    pub fn cursor_position(window: &Window) -> Option<Point<Pixels>> {
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw()
        else {
            return None;
        };
        let hwnd = HWND(handle.hwnd.get() as _);
        let mut cursor = POINT::default();
        unsafe {
            GetCursorPos(&mut cursor).ok()?;
            if GetAncestor(WindowFromPoint(cursor), GA_ROOT) != hwnd {
                return None;
            }
            if !ScreenToClient(hwnd, &mut cursor).as_bool() {
                return None;
            }
        }
        let scale = window.scale_factor();
        Some(point(
            px(cursor.x as f32 / scale),
            px(cursor.y as f32 / scale),
        ))
    }

    /// Runs the system drag loop with `url` until it is dropped or the drag is cancelled.
    /// The loop is modal: call it from a foreground task, outside any window event and App
    /// borrow. It pumps the thread's messages, so window events and (with the gpui-pre-windows
    /// patch `nested-foreground-tasks.patch`) foreground tasks keep running until the drop.
    pub fn drag_url(url: &str) {
        if let Err(error) = unsafe { drag(url) } {
            log::warn!("link drag failed: {error}");
        }
    }

    unsafe fn drag(url: &str) -> Result<()> {
        unsafe {
            let data: IDataObject = SHCreateDataObject(None, None, None::<&IDataObject>)?;
            let wide = super::wide_bytes(url);
            set_bytes(&data, CF_UNICODETEXT.0, &wide)?;
            set_bytes(&data, registered(w!("UniformResourceLocatorW"))?, &wide)?;
            let ansi = super::ansi_bytes(url);
            set_bytes(&data, registered(w!("UniformResourceLocator"))?, &ansi)?;
            let window = GetActiveWindow();
            let window = (!window.is_invalid()).then_some(window);
            // Foreground tasks run nested in the loop. The caller holds no App borrow.
            // The opt-in lasts until the next dispatch, so start no other modal loop
            // in this task after the drag returns.
            gpui_windows::allow_nested_dispatch();
            // No drop source of our own: the shell's default one ends the drag on button-up
            // and cancels it on Escape.
            SHDoDragDrop(
                window,
                &data,
                None::<&IDropSource>,
                DROPEFFECT_COPY | DROPEFFECT_LINK,
            )?;
        }
        Ok(())
    }

    unsafe fn registered(name: PCWSTR) -> Result<u16> {
        match unsafe { RegisterClipboardFormatW(name) } {
            0 => Err(windows::core::Error::from_thread()),
            format => Ok(format as u16),
        }
    }

    unsafe fn set_bytes(data: &IDataObject, format: u16, bytes: &[u8]) -> Result<()> {
        unsafe {
            let global = Owned::new(GlobalAlloc(GMEM_MOVEABLE, bytes.len())?);
            let pointer = GlobalLock(*global);
            if pointer.is_null() {
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast(), bytes.len());
            GlobalUnlock(*global).ok();
            let format = FORMATETC {
                cfFormat: format,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: *global },
                pUnkForRelease: ManuallyDrop::new(None),
            };
            // With `release` the data object owns the memory once it accepts it.
            data.SetData(&format, &medium, true)?;
            std::mem::forget(global);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, px};

    use super::{ansi_bytes, draggable_url, past_drag_distance, wide_bytes};

    #[test]
    fn only_web_and_mail_links_leave_the_app() {
        for url in [
            "https://example.com/a?b=c",
            "http://intranet.example/x",
            "mailto:someone@example.com",
        ] {
            assert!(draggable_url(url).is_some(), "{url}");
        }
        for url in [
            "tel:+491234",
            "msteams:/l/chat/0/0",
            "ms-word:ofe|u|https://contoso.sharepoint.com/a.docx",
            "onenote:https://contoso.sharepoint.com/n.one",
            "teams-profile:8:orgid:x",
            "file:///C:/Windows/System32/calc.exe",
            "\\\\203.0.113.5\\s\\x.lnk",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(draggable_url(url), None, "{url}");
        }
    }

    #[test]
    fn a_link_is_offered_as_null_terminated_utf16_and_ascii() {
        assert_eq!(wide_bytes("a:"), vec![b'a', 0, b':', 0, 0, 0]);
        assert_eq!(ansi_bytes("a:"), b"a:\0");
        assert_eq!(wide_bytes("ü"), vec![0xfc, 0, 0, 0]);
    }

    #[test]
    fn a_draggable_url_is_ascii_for_the_ansi_format() {
        for url in [
            "mailto:jürgen@example.test",
            "https://bücher.example/straße?q=ä#ö",
        ] {
            let url = draggable_url(url).expect(url);
            assert!(url.is_ascii(), "{url}");
        }
    }

    #[test]
    fn a_press_becomes_a_drag_only_past_the_system_distance_in_physical_pixels() {
        let origin = point(px(100.), px(100.));
        let drag = |x, y, scale| past_drag_distance(origin, point(px(x), px(y)), (4, 4), scale);
        assert!(!drag(100., 100., 1.));
        assert!(!drag(104., 96., 1.));
        assert!(drag(104.5, 100., 1.));
        assert!(drag(100., 95., 1.));
        // At 200 % a logical pixel is two physical ones.
        assert!(!drag(102., 100., 2.));
        assert!(drag(102.5, 100., 2.));
        assert!(drag(97.5, 100., 2.));
    }
}
