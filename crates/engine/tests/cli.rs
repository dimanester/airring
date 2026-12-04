//! The command line over the simulator (virtual, free-running clock):
//! golden outputs on the demo airspace, `--watch`, filters and exit codes.
//!
//! Golden files live in `tests/golden/`; after an intended change of the
//! output or of the demo airspace, regenerate them with
//! `AIRRING_BLESS=1 cargo test -p airring-engine --test cli` and review the
//! diff. They contain only the invented demo networks.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use airring_engine::cli::{
    CliIo, EXIT_CONSENT, EXIT_FAILED, EXIT_INTERRUPTED, EXIT_OK, EXIT_USAGE, run_cli_with,
};
use airring_engine::{SimBackend, SimScan};
use serde_json::Value;

/// 2026-12-04 10:00:00 UTC.
const WALL_MS: i64 = 1_796_378_400_000;

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn run_with(args: &str, sim: SimBackend, interrupt: Arc<AtomicBool>) -> Run {
    let args: Vec<String> = args.split_whitespace().map(String::from).collect();
    run_args(&args, sim, interrupt)
}

fn run_args(args: &[String], sim: SimBackend, interrupt: Arc<AtomicBool>) -> Run {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = {
        let mut io = CliIo {
            out: &mut out,
            err: &mut err,
            interrupt,
            wall_ms: || WALL_MS,
        };
        run_cli_with(args, Box::new(sim), &mut io)
    };
    Run {
        code,
        out: String::from_utf8(out).unwrap(),
        err: String::from_utf8(err).unwrap(),
    }
}

fn demo() -> SimBackend {
    SimBackend::demo(1).with_auto_advance()
}

fn run(args: &str) -> Run {
    run_with(args, demo(), Arc::new(AtomicBool::new(false)))
}

fn run_sim(args: &str, sim: SimBackend) -> Run {
    run_with(args, sim, Arc::new(AtomicBool::new(false)))
}

/// Compares with a golden file embedded at build time (so the test also
/// runs on the Windows host, where the source tree is not reachable);
/// `AIRRING_BLESS=1` rewrites the file instead (on the build machine).
macro_rules! golden {
    ($name:literal, $actual:expr) => {
        check_golden($name, include_str!(concat!("golden/", $name)), $actual)
    };
}

fn check_golden(name: &str, expected: &str, actual: &str) {
    if std::env::var_os("AIRRING_BLESS").is_some() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(name);
        std::fs::write(&path, actual).unwrap();
        return;
    }
    if expected != actual {
        let first = expected
            .lines()
            .zip(actual.lines())
            .position(|(a, b)| a != b)
            .unwrap_or(expected.lines().count().min(actual.lines().count()));
        panic!(
            "{name} differs at line {} (AIRRING_BLESS=1 regenerates it):\nexpected: {:?}\nactual:   {:?}",
            first + 1,
            expected.lines().nth(first),
            actual.lines().nth(first)
        );
    }
}

fn json_lines(out: &str) -> Vec<Value> {
    out.lines()
        .map(|l| serde_json::from_str(l).expect("one JSON object per line"))
        .collect()
}

#[test]
fn golden_table() {
    let r = run("");
    assert_eq!(r.code, EXIT_OK, "{}", r.err);
    assert!(r.err.is_empty(), "{}", r.err);
    assert!(r.out.contains("‹hidden›"));
    golden!("demo-table.txt", &r.out);
}

#[test]
fn golden_csv() {
    let r = run("--csv");
    assert_eq!(r.code, EXIT_OK);
    assert!(r.out.starts_with(airring_core::export::CSV_HEADER));
    golden!("demo.csv", &r.out);
}

#[test]
fn golden_json() {
    let r = run("--json");
    assert_eq!(r.code, EXIT_OK);
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["schema"], 1);
    assert_eq!(v["exported"], WALL_MS / 1000 + 1);
    assert_eq!(v["interface"], "Demo Wi-Fi 6E adapter");
    assert_eq!(v["notes"], Value::Array(Vec::new()));
    let bss = v["bss"].as_array().unwrap();
    assert!(bss.len() > 30);
    assert_eq!(bss.iter().filter(|b| b["connected"] == true).count(), 1);
    golden!("demo.json", &r.out);
}

#[test]
fn golden_advice() {
    let r = run("--advice");
    assert_eq!(r.code, EXIT_OK);
    assert!(r.out.contains("5 GHz (connected on channel 44)"));
    golden!("demo-advice.txt", &r.out);
    let r = run("--advice --json --band 5");
    assert_eq!(r.code, EXIT_OK);
    let v: Value = serde_json::from_str(&r.out).unwrap();
    let bands = v["advice"].as_array().unwrap();
    assert_eq!(bands.len(), 1);
    assert_eq!(bands[0]["band"], "5");
    assert_eq!(bands[0]["current"], 44);
    let c = bands[0]["candidates"].as_array().unwrap();
    assert!(c.iter().any(|c| c["current"] == true));
    assert!(c.iter().all(|c| c["reason_text"].is_string()));
    golden!("demo-advice-5.json", &r.out);
}

#[test]
fn table_is_sorted_by_band_channel_signal() {
    let r = run("");
    let rows: Vec<(String, u16, i32)> = r
        .out
        .lines()
        .skip(2)
        .filter(|l| l.contains(':'))
        .map(|l| {
            let cols: Vec<&str> = l.split_whitespace().collect();
            let dbm_at = cols.iter().position(|c| c.starts_with('-')).unwrap();
            let chw = cols
                .iter()
                .find(|c| c.contains('/') && !c.contains("WPA") && !c.contains(':'))
                .unwrap();
            let band_at = cols.iter().position(|c| c == chw).unwrap() - 1;
            (
                cols[band_at].to_string(),
                chw.split('/').next().unwrap().parse().unwrap(),
                cols[dbm_at].parse().unwrap(),
            )
        })
        .collect();
    assert!(rows.len() > 30);
    let key = |r: &(String, u16, i32)| {
        let b = match r.0.as_str() {
            "2.4" => 0,
            "5" => 1,
            _ => 2,
        };
        (b, r.1, -r.2)
    };
    assert!(rows.windows(2).all(|w| key(&w[0]) <= key(&w[1])));
}

#[test]
fn band_filter() {
    let r = run("--json --band 5");
    let v: Value = serde_json::from_str(&r.out).unwrap();
    let bss = v["bss"].as_array().unwrap();
    assert!(!bss.is_empty());
    assert!(bss.iter().all(|b| b["band"] == "5"));
    let r = run("--csv --band=2.4");
    assert!(r.out.lines().skip(1).all(|l| l.contains(",2.4,")));
}

#[test]
fn watch_prints_json_lines() {
    let r = run("--json --watch 10 --count 3");
    assert_eq!(r.code, EXIT_OK, "{}", r.err);
    let v = json_lines(&r.out);
    assert_eq!(v.len(), 3);
    let t: Vec<i64> = v.iter().map(|o| o["exported"].as_i64().unwrap()).collect();
    assert_eq!(t[1] - t[0], 10);
    assert_eq!(t[2] - t[1], 10);
    assert!(v.iter().all(|o| o["schema"] == 1));
}

#[test]
fn a_long_watch_period_scans_every_minute() {
    let sim = demo();
    let ctl = sim.control();
    let r = run_sim("--json --watch 300 --count 2", sim);
    let v = json_lines(&r.out);
    assert_eq!(v.len(), 2);
    let t: Vec<i64> = v.iter().map(|o| o["exported"].as_i64().unwrap()).collect();
    assert_eq!(t[1] - t[0], 300);
    // One scan a minute (the longest interval), not one per 5 s (which
    // would be 61 by then); the free-running clock may run a few rounds
    // ahead before the loop stops.
    assert!(
        (6..30).contains(&ctl.scan_requests()),
        "{}",
        ctl.scan_requests()
    );
}

#[test]
fn watch_csv_has_one_header() {
    let r = run("--csv --watch 5 --count 3 --band 6");
    assert_eq!(r.code, EXIT_OK);
    let header = airring_core::export::CSV_HEADER;
    assert_eq!(r.out.matches(header).count(), 1);
    // Three reports of the same three 6 GHz networks.
    assert_eq!(r.out.lines().count(), 1 + 3 * 3);
}

#[test]
fn watch_table_repeats_with_a_header_each() {
    let r = run("--watch 5 --count 2 --band 6");
    assert_eq!(r.code, EXIT_OK);
    assert_eq!(r.out.matches("Demo Wi-Fi 6E adapter, ").count(), 2);
    assert!(r.out.contains("2026-12-04 10:00:01 UTC"));
    assert!(r.out.contains("2026-12-04 10:00:06 UTC"));
}

#[test]
fn no_scan_reads_the_cache() {
    let sim = demo();
    let ctl = sim.control();
    let r = run_sim("--json --no-scan", sim);
    assert_eq!(r.code, EXIT_OK);
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["notes"], serde_json::json!(["NoScan", "FromCache"]));
    assert_eq!(v["exported"], WALL_MS / 1000);
    assert_eq!(ctl.scan_requests(), 0);
}

#[test]
fn a_scan_that_never_ends_still_prints_the_cache() {
    let r = run_sim("--json", demo().with_scan_outcome(SimScan::Never));
    assert_eq!(r.code, EXIT_OK);
    assert!(r.err.contains("did not finish within 5 s"), "{}", r.err);
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["notes"], serde_json::json!(["ScanTimedOut", "FromCache"]));
    assert!(v["bss"].as_array().unwrap().len() > 30);
    let r = run_sim("", demo().with_scan_outcome(SimScan::Fail(0x30005)));
    assert_eq!(r.code, EXIT_OK);
    assert!(r.err.contains("reason 0x30005"), "{}", r.err);
    assert!(
        r.out
            .lines()
            .next()
            .unwrap()
            .ends_with("list from the cache")
    );
}

#[test]
fn interfaces_are_listed_and_chosen() {
    let r = run_sim("--list-interfaces", demo().with_second_interface());
    assert_eq!(r.code, EXIT_OK);
    assert!(r.out.contains("Demo Wi-Fi 6E adapter"));
    assert!(r.out.contains("Demo USB Wi-Fi adapter"));
    assert!(r.out.contains("granted"));
    let r = run_sim("--list-interfaces --json", demo().with_second_interface());
    let v: Value = serde_json::from_str(&r.out).unwrap();
    let list = v.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["index"], 1);
    assert_eq!(list[0]["connected"], true);
    assert_eq!(list[1]["location_consent"], "granted");
    for pick in [
        "2",
        "demo usb wi-fi adapter",
        "{A1E0C0DE-0000-4000-8000-000000000002}",
    ] {
        let args = vec!["--json".to_string(), format!("--interface={pick}")];
        let r = run_args(
            &args,
            demo().with_second_interface(),
            Arc::new(AtomicBool::new(false)),
        );
        assert_eq!(r.code, EXIT_OK, "{pick}: {}", r.err);
        let v: Value = serde_json::from_str(&r.out).unwrap();
        assert_eq!(v["interface"], "Demo USB Wi-Fi adapter", "{pick}");
        assert!(
            v["bss"]
                .as_array()
                .unwrap()
                .iter()
                .all(|b| b["connected"] == false)
        );
    }
    let r = run_sim("--interface 3", demo().with_second_interface());
    assert_eq!(r.code, EXIT_FAILED);
    assert!(r.err.contains("--list-interfaces"));
}

#[test]
fn exit_codes() {
    let r = run_sim("", demo().with_consent_denied(true));
    assert_eq!(r.code, EXIT_CONSENT);
    assert!(r.err.contains("ms-settings:privacy-location"));
    assert!(r.out.is_empty());
    let r = run_sim("--list-interfaces", demo().with_consent_denied(true));
    assert_eq!(r.code, EXIT_OK);
    assert!(r.out.contains("denied"));
    assert!(r.err.contains("ms-settings:privacy-location"));

    let r = run_sim("", demo().with_no_adapter(true));
    assert_eq!(r.code, EXIT_FAILED);
    assert!(r.err.contains("no Wi-Fi adapter"));
    let r = run_sim("--list-interfaces", demo().with_no_adapter(true));
    assert_eq!(r.code, EXIT_FAILED);

    // Gone before the first result, nothing else there.
    let r = run_sim("", demo().with_adapter_gone_at(1000));
    assert_eq!(r.code, EXIT_FAILED);
    assert!(r.err.contains("went away"), "{}", r.err);

    let r = run_with("--watch 5", demo(), Arc::new(AtomicBool::new(true)));
    assert_eq!(r.code, EXIT_INTERRUPTED);
    assert!(r.err.contains("interrupted"));

    let r = run("--help");
    assert_eq!(r.code, EXIT_OK);
    assert!(r.out.starts_with("Usage: airring-cli"));
    let r = run("--version");
    assert_eq!(r.out, format!("airring {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn usage_errors() {
    for bad in [
        "--json --csv",
        "--band 3",
        "--watch 0",
        "--interval 1",
        "--count 3",
        "--csv --advice",
        "--bogus",
        "extra",
    ] {
        let r = run(bad);
        assert_eq!(r.code, EXIT_USAGE, "{bad}");
        assert!(r.err.contains("see airring-cli --help"), "{bad}");
        assert!(r.out.is_empty());
    }
}

#[test]
fn ctrl_c_ends_a_watch_after_what_was_printed() {
    let flag = Arc::new(AtomicBool::new(false));
    let f2 = Arc::clone(&flag);
    let t = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        f2.store(true, Ordering::SeqCst);
    });
    let r = run_with("--json --watch 5", demo(), flag);
    t.join().unwrap();
    assert_eq!(r.code, EXIT_INTERRUPTED);
    assert!(!json_lines(&r.out).is_empty());
    assert!(!r.err.contains("interrupted"));
}
