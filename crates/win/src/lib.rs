//! # airring-win
//!
//! Thin, safe wrappers over the Windows APIs AirRing needs (SPEC.md §1.2):
//!
//! * [`wlan`]: the Native Wi-Fi API, read-only: interfaces and their PHY
//!   types, scan requests and notifications, the BSS list with raw
//!   Information Elements, the current connection, and the location
//!   consent check;
//! * [`shell`]: open a web page or a Windows Settings page, the clipboard;
//! * [`console`]: the Ctrl+C handler of the command line;
//! * [`process`]: elevation, UI language, error dialogs, CPU time.
//!
//! The crate deals in raw data only: a BSSID is `[u8; 6]`, SSIDs and
//! Information Elements are bytes, frequencies are kHz as Windows reports
//! them; their meaning lives in `airring-core`.
//!
//! Conventions (as in LanRing's `lanring-win`):
//!
//! * **Portable surface, Windows body.** Every public item exists on every
//!   target. The real code sits behind `#[cfg(windows)]`; elsewhere
//!   functions return [`std::io::ErrorKind::Unsupported`], an empty list or
//!   `false`, so the workspace type-checks and its pure logic is tested on
//!   Linux.
//! * **windows-sys only**, no `windows` crate. Every `unsafe` block has a
//!   `// SAFETY:` comment.
//! * **Standard user only.** Nothing here needs administrator rights.
//! * **No network.** No sockets, HTTP or DNS; `scripts/check-exe-imports.sh`
//!   rejects the networking DLLs.
//! * **Read-only Wi-Fi.** Nothing here connects, disconnects, changes a
//!   profile or a system setting.

pub mod console;
pub mod process;
pub mod shell;
pub mod wlan;

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod sys;
#[cfg(all(test, windows))]
mod test_util;

pub use process::{disable_error_dialogs, is_elevated, ui_lang_ukrainian};

/// The error of every Windows-only function on other targets.
#[cfg(not(windows))]
pub(crate) fn unsupported() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "airring-win: only available on Windows",
    )
}
