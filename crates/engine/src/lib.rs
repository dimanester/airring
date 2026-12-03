//! # airring-engine
//!
//! The scan loop: asks the adapter for a fresh scan every few seconds, reads
//! the BSS list, merges it into the model and the signal history, and
//! streams events to the GUI or the CLI. It reaches the adapter only through
//! a backend trait with two implementations, the real Windows one (over
//! `airring-win`) and a simulator with virtual time (over the demo airspace
//! of `airring-core`) used by the tests and by `--demo`. See `SPEC.md`.

#![forbid(unsafe_code)]

/// Prints the command-line usage. The full CLI arrives with the scan loop;
/// until then `--cli` only reports that it is not available.
pub fn run_cli(args: &[String]) -> i32 {
    let _ = args;
    eprintln!("airring: the command line is not implemented yet");
    2
}
