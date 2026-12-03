//! # airring-core
//!
//! Platform-independent heart of AirRing: everything that can be computed
//! without the Wi-Fi adapter. It builds and is tested on Linux.
//!
//! Planned modules (see `SPEC.md`): `ie` (bounded parser of 802.11
//! Information Elements), `chan` (frequency, channel, band and occupied
//! bandwidth math), `bss` (the access point model and its merge rules),
//! `history` (signal history), `advice` (channel recommendation), `mac`
//! and `oui` (vendor from BSSID, embedded IEEE table), `export` (CSV and
//! JSON), `synth` (the deterministic demo airspace) and `format`.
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
