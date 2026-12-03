//! Shell calls of the GUI (LanRing's `shell.rs`, trimmed): open a web page
//! (the support links) or a Windows Settings page (location consent), and
//! the clipboard.
//!
//! * [`open_url`] passes a validated `http://` / `https://` URL to
//!   `ShellExecuteExW` ("open"); [`open_settings_page`] does the same for a
//!   validated `ms-settings:` URI. Neither accepts whitespace, quotes or
//!   control characters, so nothing typed or received can become a second
//!   argument or a local file. Opening a Settings page only shows it; the
//!   user decides what to change there.
//! * [`copy_to_clipboard`] puts text on the clipboard as `CF_UNICODETEXT`.
//!
//! COM: the open calls initialize a single-threaded apartment on the
//! calling thread if needed and deliberately leave it initialized
//! ([`ensure_com`]), because the shell may finish parts of the request
//! after the call returns. The GUI makes these calls off the UI thread:
//! `ShellExecuteEx` can block for a moment.

use std::io;

/// Longest URL [`open_url`] accepts.
pub const MAX_TARGET_LEN: usize = 2048;

/// Why a target was refused, as an `InvalidInput` error.
fn refuse(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why.to_string())
}

/// Whether `target` contains a character no target may carry: whitespace,
/// control characters, quotes or `<>|^`.
fn has_forbidden_char(target: &str) -> bool {
    target
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '^'))
}

/// Checks a URL for [`open_url`]: `http://` or `https://` with a host
/// after the scheme, no forbidden characters (see the module docs), at
/// most [`MAX_TARGET_LEN`] bytes.
pub fn validate_url(url: &str) -> io::Result<()> {
    if url.len() > MAX_TARGET_LEN {
        return Err(refuse("URL too long"));
    }
    if has_forbidden_char(url) {
        return Err(refuse("URL contains a forbidden character"));
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| refuse("only http(s) URLs are opened"))?;
    if rest.is_empty() || rest.starts_with('/') {
        return Err(refuse("the URL has no host"));
    }
    Ok(())
}

/// Checks a Settings URI for [`open_settings_page`]: `ms-settings:`
/// followed by 1 to 64 ASCII letters, digits or `-`.
pub fn validate_settings_page(uri: &str) -> io::Result<()> {
    let page = uri
        .strip_prefix("ms-settings:")
        .ok_or_else(|| refuse("only ms-settings: pages are opened"))?;
    if page.is_empty() || page.len() > 64 {
        return Err(refuse("bad ms-settings page name length"));
    }
    if !page.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(refuse("bad character in ms-settings page name"));
    }
    Ok(())
}

/// Opens a validated URL (see [`validate_url`]) in the default browser.
pub fn open_url(url: &str) -> io::Result<()> {
    validate_url(url)?;
    #[cfg(windows)]
    return imp::shell_execute("open", url);
    #[cfg(not(windows))]
    Err(crate::unsupported())
}

/// Opens a Windows Settings page such as `ms-settings:privacy-location`
/// (see [`validate_settings_page`]). Only shows the page.
pub fn open_settings_page(uri: &str) -> io::Result<()> {
    validate_settings_page(uri)?;
    #[cfg(windows)]
    return imp::shell_execute("open", uri);
    #[cfg(not(windows))]
    Err(crate::unsupported())
}

/// COM for shell calls on this thread, intentionally left initialized
/// (see the module docs). No-op off Windows.
pub fn ensure_com() {
    #[cfg(windows)]
    imp::ensure_com();
}

/// Puts `text` on the clipboard as `CF_UNICODETEXT`.
pub fn copy_to_clipboard(text: &str) -> io::Result<()> {
    #[cfg(windows)]
    return imp::copy_to_clipboard(text);
    #[cfg(not(windows))]
    {
        let _ = text;
        Err(crate::unsupported())
    }
}

#[cfg(windows)]
mod imp {
    use std::io;

    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    use windows_sys::Win32::UI::Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use crate::com::ComInit;
    use crate::sys::wide_z;

    pub(super) fn ensure_com() {
        if let Ok(guard) = ComInit::sta() {
            std::mem::forget(guard);
        }
    }

    pub(super) fn shell_execute(verb: &str, file: &str) -> io::Result<()> {
        ensure_com();
        let verb = wide_z(verb);
        let file = wide_z(file);
        // SAFETY: plain data; all-zero is a valid "unset" for every field.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        // SAFETY: all string pointers stay alive until the call returns.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Holds the clipboard open; closes it on drop.
    struct OpenedClipboard;

    impl OpenedClipboard {
        /// Another process may hold the clipboard for a moment: retry
        /// briefly.
        fn open() -> io::Result<OpenedClipboard> {
            let mut attempt = 0;
            loop {
                // SAFETY: plain FFI call (no owner window).
                if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                    return Ok(OpenedClipboard);
                }
                if attempt == 20 {
                    return Err(io::Error::last_os_error());
                }
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }

    impl Drop for OpenedClipboard {
        fn drop(&mut self) {
            // SAFETY: we opened it.
            unsafe { CloseClipboard() };
        }
    }

    pub(super) fn copy_to_clipboard(text: &str) -> io::Result<()> {
        let wide = wide_z(text);
        let bytes = wide.len() * 2;
        let _clip = OpenedClipboard::open()?;
        // SAFETY: the clipboard is open.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: plain FFI call.
        let mem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) };
        if mem.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `mem` is a fresh movable block of `bytes` bytes.
        let dst = unsafe { GlobalLock(mem) };
        if dst.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: we still own `mem`.
            unsafe { GlobalFree(mem) };
            return Err(err);
        }
        // SAFETY: `dst` is writable for `bytes` bytes; regions do not
        // overlap.
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst.cast::<u16>(), wide.len());
            GlobalUnlock(mem);
        }
        // SAFETY: on success the system owns `mem`; on failure we free it.
        if unsafe { SetClipboardData(u32::from(CF_UNICODETEXT), mem as HANDLE) }.is_null() {
            let err = io::Error::last_os_error();
            // SAFETY: still ours.
            unsafe { GlobalFree(mem) };
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_urls_pass() {
        for ok in [
            "https://github.com/dimanester/airring",
            "http://example.com/",
            "https://example.com:8443/path?q=1",
        ] {
            assert!(validate_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "http://",
            "https:///x",
            "file:///C:/Windows",
            "C:\\Windows\\notepad.exe",
            "notepad.exe",
            "\\\\192.168.77.20",
            "http://a b",
            "http://a\"b",
            "http://a\u{0}b",
            "http://a\tb",
            "http://a|b",
            "ms-settings:privacy-location",
        ] {
            let e = validate_url(bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad}");
            assert!(open_url(bad).is_err(), "{bad}");
        }
        let long = format!("https://{}", "a".repeat(MAX_TARGET_LEN));
        assert!(validate_url(&long).is_err());
    }

    #[test]
    fn only_plain_settings_pages_pass() {
        for ok in ["ms-settings:privacy-location", "ms-settings:network-wifi"] {
            assert!(validate_settings_page(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "ms-settings:",
            "ms-settings:privacy location",
            "ms-settings:privacy-location?x=1",
            "ms-settings:..\\x",
            "https://example.com/",
            "MS-SETTINGS:privacy-location",
        ] {
            let e = validate_settings_page(bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad}");
            assert!(open_settings_page(bad).is_err(), "{bad}");
        }
        let long = format!("ms-settings:{}", "a".repeat(65));
        assert!(validate_settings_page(&long).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn clipboard_call_is_opt_in() {
        // Only checks the call; the content is the user's, so it is not
        // read back or restored (the test runs on the build host only).
        if std::env::var_os("AIRRING_CLIPBOARD_TEST").is_some() {
            copy_to_clipboard("AirRing clipboard test").expect("clipboard");
        }
        ensure_com();
    }
}
