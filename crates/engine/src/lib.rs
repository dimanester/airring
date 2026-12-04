//! # airring-engine
//!
//! The scan loop: asks the adapter for a fresh scan every few seconds, reads
//! the BSS list, merges it into the model and streams events to the GUI or
//! the CLI. It reaches the adapter only through a backend trait with two
//! implementations, the real Windows one (over `airring-win`) and a
//! simulator (over the demo airspace of `airring-core`) used by the tests
//! and by `--demo`. See `SPEC.md` §1.3 and the crate README.
//!
//! * [`backend`]: the [`Backend`] trait and its value types.
//! * [`monitor`]: the scan loop ([`start`], [`MonitorHandle`], [`Event`],
//!   [`Snapshot`]).
//! * [`sim`]: [`SimBackend`], the simulator (virtual or wall clock).
//! * [`winnet`]: [`WinBackend`], the real adapter.
//! * [`cli`]: the command line ([`run_cli`]; binary `airring-cli`).
//!
//! The crate has no unsafe code; everything that needs it lives in
//! `airring-win`.

#![forbid(unsafe_code)]

pub mod backend;
pub mod cli;
pub mod monitor;
pub mod sim;
pub mod winnet;

pub use backend::{Backend, ConnInfo, ConsentState, IfaceInfo, ScanWait, Wake};
pub use cli::run_cli;
pub use monitor::{Event, MonitorConfig, MonitorHandle, Note, Snapshot, start};
pub use sim::{SimBackend, SimClock, SimControl, SimOptions, SimScan};
pub use winnet::WinBackend;
