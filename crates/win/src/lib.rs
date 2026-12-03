//! # airring-win
//!
//! Thin, safe wrappers over the Windows APIs AirRing needs: the Native Wi-Fi
//! API (wlanapi: interfaces, scan requests and notifications, the BSS list
//! with raw Information Elements, the current connection), the location
//! consent check, and the shell / process helpers shared with RingScan.
//!
//! Conventions (as in RingScan's `ringscan-win`):
//!
//! * **Portable surface, Windows body.** Every public item exists on every
//!   target. The real code sits behind `#[cfg(windows)]`; elsewhere
//!   functions return [`std::io::ErrorKind::Unsupported`], an empty list or
//!   `false`, so the workspace type-checks and its pure logic is tested on
//!   Linux.
//! * **windows-sys only**, no `windows` crate.
//! * **Standard user only.** Nothing here needs administrator rights.
//! * **No network.** No sockets, HTTP or DNS; `scripts/check-exe-imports.sh`
//!   rejects the networking DLLs.

pub mod wlan;
