//! The CLI against hostile input and a hostile terminal (the M4 security
//! review): SSIDs and adapter names full of terminal escapes, bidi and
//! invisible characters in every output format; a report stream that
//! closes (`airring-cli --watch 2 | head`) or fails; arguments that are
//! huge, negative, unknown or out of range.

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::time::Duration;

use airring_core::bss::Observation;
use airring_core::ie::build::Builder;
use airring_engine::cli::{CliIo, EXIT_FAILED, EXIT_OK, EXIT_USAGE, run_cli_with};
use airring_engine::{Backend, ConnInfo, IfaceInfo, ScanWait, SimBackend, Wake};

const IFACE: &str = "0dd00000-0000-4000-8000-0000000000e1";

/// SSIDs a hostile transmitter may send (≤ 32 bytes each).
fn hostile_ssids() -> Vec<Vec<u8>> {
    vec![
        b"\x1B[2J\x1B[H\x1B]0;pwned\x07".to_vec(),
        b"ok\rHomeNet".to_vec(),
        b"\x1B[31mred\x1B[0m\n".to_vec(),
        "\u{9B}31m C1".as_bytes().to_vec(),
        "Home\u{200B}Net".as_bytes().to_vec(),
        "\u{202E}teNemoH".as_bytes().to_vec(),
        "Home\u{2028}Net".as_bytes().to_vec(),
        b"=HYPERLINK(\"x\")".to_vec(),
        b"a;=1+1,\"q\"".to_vec(),
        vec![0xFF; 32],
        b" HomeNet ".to_vec(),
    ]
}

/// A backend that hears only hostile names, on an adapter whose
/// description is hostile too.
struct Hostile {
    now: u64,
}

impl Backend for Hostile {
    fn interfaces(&mut self) -> io::Result<Vec<IfaceInfo>> {
        Ok(vec![IfaceInfo {
            id: IFACE.into(),
            description: "Wi-Fi \u{1B}]0;title\u{7}\r\u{202E}".into(),
            connected: true,
            state: "connected".into(),
            six_ghz: false,
        }])
    }
    fn request_scan(&mut self, _iface: &str) -> io::Result<()> {
        Ok(())
    }
    fn wait_scan(&mut self, _iface: &str, _timeout: Duration) -> ScanWait {
        ScanWait::Completed
    }
    fn bss_list(&mut self, _iface: &str) -> io::Result<Vec<Observation>> {
        let ie = Builder::new()
            .ssid(b"x")
            .rates(true)
            .ds(6)
            .wps("\u{1B}[1mRouter\r\n", "=maker")
            .finish();
        Ok(hostile_ssids()
            .into_iter()
            .enumerate()
            .map(|(i, ssid)| Observation {
                bssid: [0x02, 0x11, 0x22, 0x33, 0x44, i as u8],
                ssid,
                phy_type: 7,
                rssi_dbm: -50 - i as i32,
                link_quality: 60,
                center_khz: 2_437_000,
                beacon_period: 100,
                capability: 0x0011,
                in_reg_domain: true,
                ie: ie.clone(),
                seen_ms: self.now,
                connected: i == 0,
            })
            .collect())
    }
    fn connection(&mut self, _iface: &str) -> io::Result<Option<ConnInfo>> {
        Ok(Some(ConnInfo {
            ssid: airring_core::text::ssid_display(b"\x1B[2J\x1B[H\x1B]0;pwned\x07"),
            bssid: [0x02, 0x11, 0x22, 0x33, 0x44, 0],
            signal_quality: 80,
            rssi_dbm: Some(-50),
            rx_rate_kbps: 1000,
            tx_rate_kbps: 1000,
            phy: "802.11n".into(),
            auth: "WPA2-PSK".into(),
            cipher: "CCMP".into(),
        }))
    }
    fn now_ms(&self) -> u64 {
        self.now
    }
    fn sleep_until(&mut self, until_ms: u64, wake: &Wake) {
        if wake.wait(Duration::from_millis(1)) {
            return;
        }
        self.now = self.now.max(until_ms.min(self.now + 1000));
    }
}

/// Runs the CLI with `out` as the report stream, in a thread, and gives
/// up after 20 s (a run that ignores a closed pipe would never end).
fn run_with_out<W: Write + Send + 'static>(
    args: &str,
    backend: Box<dyn Backend>,
    mut out: W,
) -> (i32, String, W) {
    let args: Vec<String> = args.split_whitespace().map(String::from).collect();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut err = Vec::new();
        let code = {
            let mut io = CliIo {
                out: &mut out,
                err: &mut err,
                interrupt: Arc::new(AtomicBool::new(false)),
                wall_ms: || 1_796_378_400_000,
            };
            run_cli_with(&args, backend, &mut io)
        };
        let _ = tx.send((code, String::from_utf8_lossy(&err).into_owned(), out));
    });
    rx.recv_timeout(Duration::from_secs(20))
        .expect("the CLI run did not end")
}

/// What a terminal must never receive from the radio or the OS.
fn assert_terminal_safe(text: &str, what: &str) {
    for c in text.chars() {
        let ok_ws = c == '\n' || (c == '\r' && what.contains("csv"));
        assert!(
            ok_ws
                || !(c.is_control()
                    || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')),
            "{what}: U+{:04X} reached the output:\n{text}",
            u32::from(c)
        );
    }
}

#[test]
fn hostile_names_never_reach_the_terminal_raw() {
    for args in [
        "",
        "--all",
        "--advice",
        "--json",
        "--csv",
        "--advice --json",
        "--watch 2 --count 2",
        "--watch 2 --count 2 --json",
        "--watch 2 --count 2 --csv",
        "--list-interfaces",
        "--list-interfaces --json",
    ] {
        let (code, err, out) = run_with_out(args, Box::new(Hostile { now: 0 }), Vec::new());
        assert_eq!(code, EXIT_OK, "{args}: {err}");
        let out = String::from_utf8(out).unwrap();
        let what = if args.contains("--csv") { "csv" } else { "out" };
        assert_terminal_safe(&out, &format!("{args} {what}"));
        assert_terminal_safe(&err, &format!("{args} stderr"));
        if args.contains("--csv") {
            // CR only as part of a record end.
            assert_eq!(out.matches('\r').count(), out.matches("\r\n").count());
            let reports = if args.contains("--watch") { 2 } else { 1 };
            let records = out.matches("\r\n").count();
            assert_eq!(records, 1 + reports * hostile_ssids().len(), "{out}");
        }
        if args.contains("--json") && !args.contains("--watch") {
            serde_json::from_str::<serde_json::Value>(&out).expect("valid JSON");
        }
        if args.is_empty() {
            // The escaped forms are what the reader sees.
            assert!(out.contains("\\x1B[2J"), "{out}");
            assert!(out.contains("Home\\u{200B}Net"), "{out}");
            assert!(out.contains("\\x20HomeNet\\x20"), "{out}");
        }
    }
}

/// A report stream that accepts `room` bytes, then fails like a pipe
/// whose reader went away (or with another error).
struct Closing {
    room: usize,
    kind: io::ErrorKind,
    writes_after_close: usize,
}

impl Write for Closing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.room == 0 {
            self.writes_after_close += 1;
            return Err(self.kind.into());
        }
        let n = buf.len().min(self.room);
        self.room -= n;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.room == 0 {
            return Err(self.kind.into());
        }
        Ok(())
    }
}

#[test]
fn a_closed_pipe_ends_the_run_cleanly() {
    for (args, room) in [
        // `airring-cli --watch 2 | head -3`: endless without the fix.
        ("--watch 2", 300),
        ("--watch 2 --json", 100),
        ("--watch 2 --csv", 50),
        ("", 10),
        ("--advice", 10),
        ("--list-interfaces", 5),
        ("--help", 5),
        ("--version", 0),
    ] {
        let sim = SimBackend::demo(1).with_auto_advance();
        let out = Closing {
            room,
            kind: io::ErrorKind::BrokenPipe,
            writes_after_close: 0,
        };
        let (code, err, out) = run_with_out(args, Box::new(sim), out);
        assert_eq!(code, EXIT_OK, "{args:?}: {err}");
        assert!(
            err.is_empty(),
            "{args:?}: a closed pipe is not an error: {err}"
        );
        assert!(out.writes_after_close <= 1, "{args:?}: kept writing");
    }
}

#[test]
fn other_write_errors_fail_the_run() {
    let sim = SimBackend::demo(1).with_auto_advance();
    let out = Closing {
        room: 20,
        kind: io::ErrorKind::Other,
        writes_after_close: 0,
    };
    let (code, err, _) = run_with_out("--watch 2", Box::new(sim), out);
    assert_eq!(code, EXIT_FAILED);
    assert!(err.contains("cannot write the output"), "{err}");
}

#[test]
fn odd_arguments_are_usage_errors() {
    for args in [
        "--watch 1",
        "--watch 0",
        "--watch -5",
        "--watch=-5",
        "--watch 86401",
        "--watch 99999999999999999999999999",
        "--watch 1e3",
        "--watch",
        "--interval 1",
        "--interval 0",
        "--interval -2",
        "--interval 61",
        "--interval 18446744073709551616",
        "--count 0",
        "--watch 5 --count -1",
        "--count 3",
        "--band 7",
        "--band",
        "--interface",
        "--interface= ",
        "--json --csv",
        "--advice --csv",
        "--list-interfaces --band 5",
        "--bogus",
        "-x",
        "stray",
        "--json=yes",
        "--demo=1",
    ] {
        let sim = SimBackend::demo(1).with_auto_advance();
        let (code, err, out) = run_with_out(args, Box::new(sim), Vec::new());
        assert_eq!(code, EXIT_USAGE, "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}");
        assert!(err.starts_with("airring: "), "{args:?}: {err}");
        assert_terminal_safe(&err, "usage");
    }
    // A hostile value is not echoed raw.
    let sim = SimBackend::demo(1).with_auto_advance();
    let (code, err, _) = run_with_out("--band \u{1B}[2J\u{202E}", Box::new(sim), Vec::new());
    assert_eq!(code, EXIT_USAGE);
    assert_terminal_safe(&err, "usage");
}
