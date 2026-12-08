//! Hands a link to another app by drag and drop, as a URL the way a browser offers one.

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

/// The URL as null-terminated ANSI for `UniformResourceLocator`, when it is plain ASCII
/// (a parsed URL always is; anything else is left to the Unicode formats).
#[cfg(any(windows, test))]
fn ansi_bytes(url: &str) -> Option<Vec<u8>> {
    url.is_ascii().then(|| url.bytes().chain([0]).collect())
}

#[cfg(windows)]
pub use windows_drag::{drag_rect, drag_url, left_button_down};

#[cfg(windows)]
mod windows_drag {
    use std::mem::ManuallyDrop;

    use windows::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
    };
    use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::{
        CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_LINK, IDropSource,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, GetKeyState, VK_LBUTTON};
    use windows::Win32::UI::Shell::{SHCreateDataObject, SHDoDragDrop};
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXDRAG, SM_CYDRAG};
    use windows::core::{Owned, PCWSTR, Result, w};

    /// How far, in physical pixels, the pointer may move either side of a press before it
    /// becomes a drag (the user's system setting).
    pub fn drag_rect() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) }
    }

    /// Whether the logical left button is still down, as far as this thread's input has gone.
    pub fn left_button_down() -> bool {
        unsafe { GetKeyState(i32::from(VK_LBUTTON.0)) < 0 }
    }

    /// Runs the system drag loop with `url` until it is dropped or the drag is cancelled.
    /// The loop is modal: call it from the UI thread, outside any window event.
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
            if let Some(ansi) = super::ansi_bytes(url) {
                set_bytes(&data, registered(w!("UniformResourceLocator"))?, &ansi)?;
            }
            let window = GetActiveWindow();
            let window = (!window.is_invalid()).then_some(window);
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
    use super::{ansi_bytes, draggable_url, wide_bytes};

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
        assert_eq!(ansi_bytes("a:").as_deref(), Some(&b"a:\0"[..]));
    }

    #[test]
    fn a_non_ascii_link_gets_no_ansi_copy() {
        assert_eq!(ansi_bytes("mailto:jürgen@example.test"), None);
        assert_eq!(wide_bytes("ü"), vec![0xfc, 0, 0, 0]);
    }
}
