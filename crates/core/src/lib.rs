//! # airring-core
//!
//! Platform-independent heart of AirRing: everything that can be computed
//! without the Wi-Fi adapter. It builds and is tested on Linux. The design
//! of every module is in `SPEC.md` (§1.1).
//!
//! * [`ie`]: bounded parser of 802.11 Information Elements.
//! * [`chan`]: frequency, channel, band and occupied bandwidth math.
//! * [`bss`]: the access point model, its merge rules and physical AP
//!   grouping.
//! * [`history`]: per-BSSID signal history.
//! * [`advice`]: channel recommendation.
//! * [`mac`] and [`oui`]: MAC addresses and the embedded IEEE vendor table.
//! * [`text`]: sanitizing names (SSIDs, WPS strings) that came from the
//!   radio.
//! * [`export`]: CSV and JSON.
//! * [`synth`]: the deterministic demo airspace.
//! * [`format`](mod@format): human-readable numbers (uk / en).
//! * [`types`]: small value types shared by the modules above.
//!
//! Rule for every parser in this crate: radio input is untrusted, and the
//! release build aborts on panic, so parsers never index, unwrap or
//! allocate without a bound; they return `None` / an error instead.

#![forbid(unsafe_code)]

pub mod advice;
pub mod bss;
pub mod chan;
pub mod export;
pub mod format;
pub mod history;
pub mod ie;
pub mod mac;
pub mod oui;
pub mod synth;
pub mod text;
pub mod types;

pub use mac::Mac;

/// UI language for the [`format`](mod@format) helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    /// Ukrainian: decimal comma, grouped thousands with a no-break space.
    Uk,
    /// English: decimal point, grouped thousands with a comma.
    En,
}
