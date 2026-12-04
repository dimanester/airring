//! The headless command line (SPEC.md §1.3): `airring-cli [options]` and
//! `airring.exe --cli [options]`.
//!
//! [`run_cli`] parses the arguments, creates the backend (the real
//! adapter, or the simulator with `--demo`), installs the Ctrl+C handler
//! and runs [`run_cli_with`], which does the work over any [`Backend`]
//! (the tests drive it over the simulator on a virtual clock). Parsing
//! follows LanRing's: `--opt value` and `--opt=value`; a bare `--cli` mode
//! switch is ignored.
//!
//! The scan itself is the scan loop of [`crate::monitor`]: one round (a
//! scan, up to 5 s for its end, then the list), or with `--watch` one
//! report every few seconds until Ctrl+C (or `--count` reports).
//!
//! Output goes to stdout: an aligned table (padded by terminal columns:
//! wide characters count two, combining marks none) sorted by band,
//! channel and signal (default), `--json` (core `export::to_json`, schema 1; with
//! `--watch` one compact object per line) or `--csv` (core
//! `export::to_csv`; with `--watch` the header once, then rows). `--advice`
//! prints the ranked channels per band instead of the networks. Notes and
//! errors go to stderr.
//!
//! Exit codes: 0 done; 1 could not run (no Wi-Fi adapter, the WLAN
//! service stopped, the interface not found, no result); 2 usage; 3
//! location consent denied (with the Settings hint on stderr); 130
//! interrupted by Ctrl+C (what was printed stays).
//!
//! Output safety: radio texts arrive already escaped (`text::ssid_display`)
//! or sanitized (WPS names); every table cell and header also goes
//! through [`terminal_safe`], so no control character (ESC, CR, BEL, …),
//! bidi control or line separator ever reaches the terminal raw, whatever
//! its source (the OS's adapter description included). A report stream
//! that is closed (`airring-cli --watch 5 | head`) ends the run with
//! exit code 0; any other write error with 1. Nothing here panics on
//! output: there is no `print!`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use airring_core::advice::{BandAdvice, Candidate, Reason, Verdict};
use airring_core::bss::{ApGroupId, Bss};
use airring_core::export::{
    self, Clock, ExportMeta, auth_label, band_label, generation_label, width_label,
};
use airring_core::format::utc_iso;
use airring_core::types::{Auth, Band};
use serde::Serialize;

use crate::backend::{Backend, IfaceInfo};
use crate::monitor::{self, Event, MonitorConfig, Note, Snapshot, ids_equal};
use crate::sim::SimBackend;
use crate::winnet::WinBackend;

/// The program version (`--version`, the JSON `tool`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Exit code: done.
pub const EXIT_OK: i32 = 0;
/// Exit code: could not run.
pub const EXIT_FAILED: i32 = 1;
/// Exit code: usage error.
pub const EXIT_USAGE: i32 = 2;
/// Exit code: location consent denied.
pub const EXIT_CONSENT: i32 = 3;
/// Exit code: interrupted by Ctrl+C.
pub const EXIT_INTERRUPTED: i32 = 130;

/// Seed of the demo airspace for `--demo`.
pub const DEMO_SEED: u64 = 1;
/// How long a one-shot run waits for its first result (real time).
const FIRST_RESULT_WAIT: Duration = Duration::from_secs(30);
/// How often the event wait checks for Ctrl+C.
const POLL: Duration = Duration::from_millis(100);
/// Longest vendor name in the table, characters.
const VENDOR_CHARS: usize = 24;
/// Advice candidates shown per band without `--all`.
const ADVICE_TOP: usize = 5;

const USAGE: &str = "\
Usage: airring-cli [options]
       airring.exe --cli [options]

Scans for Wi-Fi networks (access points) and prints what the adapter hears.
Read-only: it asks Windows for a scan and reads the list; it never connects.

Output:
  --json                  JSON (schema 1); with --watch one object per line
  --csv                   CSV with a fixed header (default: a table)
  --advice                the best channels per band instead of the networks
  --all                   also list networks missing from the latest scan
                          (with --watch) and every channel option (--advice)

Scan:
  --interface <name|id|#> the Wi-Fi interface (see --list-interfaces)
  --band <2.4|5|6>        only this band
  --no-scan               do not ask for a scan: read the list Windows holds
                          (it refreshes it by itself about once a minute)
  --watch <seconds>       keep scanning and print a report every <seconds>
                          (2..86400) until Ctrl+C
  --count <n>             with --watch: stop after <n> reports
  --interval <seconds>    time between scans (2..60; default 5, with --watch
                          the watch period up to 60)
  --demo                  a simulated apartment building instead of the
                          adapter (no Wi-Fi access at all)

Other:
  --list-interfaces       list the Wi-Fi interfaces and exit (--json too)
  --version               print the version
  -h, --help              this help

Exit codes: 0 done, 1 could not run (no Wi-Fi adapter, interface not found),
2 usage error, 3 Windows denies access (location consent), 130 interrupted.
";

const CONSENT_HINT: &str = "\
Windows does not let this app see Wi-Fi networks. Turn on Location services
and \"Let desktop apps access your location\" in Settings > Privacy & security
> Location (ms-settings:privacy-location), then try again. AirRing does not
use your location; Windows guards Wi-Fi scan results this way.";

/// The output format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// A human-readable table.
    #[default]
    Table,
    /// `export::to_json`.
    Json,
    /// `export::to_csv`.
    Csv,
}

/// The options of a scan.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanArgs {
    /// The output format.
    pub format: Format,
    /// `--interface`.
    pub interface: Option<String>,
    /// `--band`.
    pub band: Option<Band>,
    /// `--watch`, seconds.
    pub watch: Option<u64>,
    /// `--count`.
    pub count: Option<u64>,
    /// `--interval`, seconds.
    pub interval: Option<u64>,
    /// `--advice`.
    pub advice: bool,
    /// `--all`.
    pub all: bool,
    /// `--no-scan`.
    pub no_scan: bool,
    /// `--demo`.
    pub demo: bool,
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `-h`.
    Help,
    /// `--version`.
    Version,
    /// `--list-interfaces`.
    ListInterfaces {
        /// JSON output.
        json: bool,
        /// Over the simulator.
        demo: bool,
    },
    /// A scan.
    Scan(ScanArgs),
}

/// Parses the arguments after the program name (`--cli` may be among
/// them). `Err` is a usage error.
pub fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut a = ScanArgs::default();
    let (mut help, mut version, mut list, mut json, mut csv) = (false, false, false, false, false);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v.to_string())),
            _ => (arg.as_str(), None),
        };
        let mut value = |name: &str| -> Result<String, String> {
            match inline.clone() {
                Some(v) => Ok(v),
                None => it.next().cloned().ok_or(format!("{name} needs a value")),
            }
        };
        let flag = |name: &str| -> Result<(), String> {
            match &inline {
                Some(_) => Err(format!("{name} takes no value")),
                None => Ok(()),
            }
        };
        match key {
            "-h" | "--help" | "/?" => help = true,
            "--cli" => flag(key)?,
            "--version" | "-V" => version = true,
            "--json" => {
                flag(key)?;
                json = true;
            }
            "--csv" => {
                flag(key)?;
                csv = true;
            }
            "--advice" => {
                flag(key)?;
                a.advice = true;
            }
            "--all" => {
                flag(key)?;
                a.all = true;
            }
            "--no-scan" => {
                flag(key)?;
                a.no_scan = true;
            }
            "--demo" => {
                flag(key)?;
                a.demo = true;
            }
            "--list-interfaces" => {
                flag(key)?;
                list = true;
            }
            "--interface" => {
                let v = value(key)?;
                if v.trim().is_empty() {
                    return Err("--interface needs a name, id or number".into());
                }
                a.interface = Some(v.trim().to_string());
            }
            "--band" => {
                let v = value(key)?;
                a.band = Some(
                    match v
                        .to_ascii_lowercase()
                        .replace(char::is_whitespace, "")
                        .trim_end_matches("ghz")
                    {
                        "2.4" | "2" | "24" => Band::G2_4,
                        "5" => Band::G5,
                        "6" => Band::G6,
                        _ => return Err(format!("--band: not 2.4, 5 or 6: {}", shorten(&v))),
                    },
                );
            }
            "--watch" => a.watch = Some(number(key, &value(key)?, 2, 86_400)?),
            "--count" => a.count = Some(number(key, &value(key)?, 1, 1_000_000)?),
            "--interval" => a.interval = Some(number(key, &value(key)?, 2, 60)?),
            k if k.starts_with('-') && k.len() > 1 => {
                return Err(format!("unknown option: {}", shorten(k)));
            }
            _ => return Err(format!("unexpected argument: {}", shorten(arg))),
        }
    }
    if help {
        return Ok(Command::Help);
    }
    if version {
        return Ok(Command::Version);
    }
    if json && csv {
        return Err("--json and --csv cannot be combined".into());
    }
    a.format = if json {
        Format::Json
    } else if csv {
        Format::Csv
    } else {
        Format::Table
    };
    if list {
        if a.advice
            || a.all
            || a.no_scan
            || a.watch.is_some()
            || a.count.is_some()
            || a.interval.is_some()
            || a.interface.is_some()
            || a.band.is_some()
            || csv
        {
            return Err("--list-interfaces takes only --json and --demo".into());
        }
        return Ok(Command::ListInterfaces { json, demo: a.demo });
    }
    if a.advice && csv {
        return Err("--advice has no CSV form (use the table or --json)".into());
    }
    if a.count.is_some() && a.watch.is_none() {
        return Err("--count needs --watch".into());
    }
    Ok(Command::Scan(a))
}

fn number(name: &str, v: &str, min: u64, max: u64) -> Result<u64, String> {
    let n: u64 = v
        .trim()
        .parse()
        .map_err(|_| format!("{name}: not a number: {}", shorten(v)))?;
    if !(min..=max).contains(&n) {
        return Err(format!("{name}: {n} is outside {min}..={max}"));
    }
    Ok(n)
}

/// A user string cut for an error message.
fn shorten(s: &str) -> String {
    let mut out: String = terminal_safe(s).chars().take(60).collect();
    if s.chars().count() > 60 {
        out.push('…');
    }
    out
}

/// Where [`run_cli_with`] writes and what it reads besides the arguments.
pub struct CliIo<'a> {
    /// The report.
    pub out: &'a mut dyn Write,
    /// Notes and errors.
    pub err: &'a mut dyn Write,
    /// Set by Ctrl+C.
    pub interrupt: Arc<AtomicBool>,
    /// The wall clock, unix ms (tests pass a fixed one).
    pub wall_ms: fn() -> i64,
}

/// The system clock in unix ms.
pub fn system_wall_ms() -> i64 {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// Runs the CLI with the arguments after the program name and returns the
/// process exit code (see the module docs).
pub fn run_cli(args: &[String]) -> i32 {
    let cmd = match parse_args(args) {
        Ok(c) => c,
        Err(e) => {
            // Not `eprintln!`: it panics when stderr is a closed pipe.
            let _ = writeln!(io::stderr(), "airring: {e}\n(see airring-cli --help)");
            return EXIT_USAGE;
        }
    };
    let interrupt = Arc::new(AtomicBool::new(false));
    if matches!(cmd, Command::Scan(_)) {
        let flag = Arc::clone(&interrupt);
        // Without a console (or off Windows) there is no Ctrl+C to catch.
        let _ = airring_win::console::on_ctrl_c(move || flag.store(true, Ordering::SeqCst));
    }
    let demo = match &cmd {
        Command::Scan(a) => a.demo,
        Command::ListInterfaces { demo, .. } => *demo,
        _ => false,
    };
    let backend: Box<dyn Backend> = if demo {
        Box::new(SimBackend::demo_realtime(DEMO_SEED))
    } else {
        Box::new(WinBackend::new())
    };
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr();
    let mut io = CliIo {
        out: &mut out,
        err: &mut err,
        interrupt,
        wall_ms: system_wall_ms,
    };
    let code = execute(cmd, backend, &mut io);
    match io.out.flush() {
        Err(e) if code == EXIT_OK => output_failed(&e, io.err),
        _ => code,
    }
}

/// The exit code after a failed write of the report: a closed pipe
/// (`| head`) is a normal end; anything else is reported and fails.
fn output_failed(e: &io::Error, err: &mut dyn Write) -> i32 {
    if e.kind() == io::ErrorKind::BrokenPipe {
        EXIT_OK
    } else {
        let _ = writeln!(err, "airring: cannot write the output: {e}");
        EXIT_FAILED
    }
}

/// Writes the whole report text; [`output_failed`] decides the exit code
/// of an error.
fn emit(io: &mut CliIo<'_>, text: &str) -> Result<(), i32> {
    io.out
        .write_all(text.as_bytes())
        .and_then(|()| io.out.flush())
        .map_err(|e| output_failed(&e, io.err))
}

/// [`run_cli`] over a given backend with explicit streams (tests). `--demo`
/// is accepted and changes nothing: the backend is the one given.
pub fn run_cli_with(args: &[String], backend: Box<dyn Backend>, io: &mut CliIo<'_>) -> i32 {
    match parse_args(args) {
        Ok(cmd) => execute(cmd, backend, io),
        Err(e) => {
            let _ = writeln!(io.err, "airring: {e}\n(see airring-cli --help)");
            EXIT_USAGE
        }
    }
}

fn execute(cmd: Command, backend: Box<dyn Backend>, io: &mut CliIo<'_>) -> i32 {
    match cmd {
        Command::Help => emit(io, USAGE).map_or_else(|c| c, |()| EXIT_OK),
        Command::Version => {
            emit(io, &format!("airring {VERSION}\n")).map_or_else(|c| c, |()| EXIT_OK)
        }
        Command::ListInterfaces { json, .. } => list_interfaces(backend, json, io),
        Command::Scan(a) => scan(&a, backend, io),
    }
}

const NO_ADAPTER: &str =
    "airring: no Wi-Fi adapter found (or the WLAN AutoConfig service is not running)";

// ---------------------------------------------------------------------------
// --list-interfaces
// ---------------------------------------------------------------------------

/// One interface in `--list-interfaces --json`.
#[derive(Serialize)]
struct IfaceJson<'a> {
    index: usize,
    id: &'a str,
    description: &'a str,
    state: &'a str,
    connected: bool,
    six_ghz_possible: bool,
    location_consent: &'a str,
}

fn list_interfaces(mut backend: Box<dyn Backend>, json: bool, io: &mut CliIo<'_>) -> i32 {
    let list = match backend.interfaces() {
        Ok(l) if !l.is_empty() => l,
        _ => {
            let _ = writeln!(io.err, "{NO_ADAPTER}");
            return EXIT_FAILED;
        }
    };
    let consent: Vec<&str> = list
        .iter()
        .map(|i| backend.consent(&i.id).label())
        .collect();
    if json {
        let v: Vec<IfaceJson<'_>> = list
            .iter()
            .zip(&consent)
            .enumerate()
            .map(|(n, (i, c))| IfaceJson {
                index: n + 1,
                id: &i.id,
                description: &i.description,
                state: &i.state,
                connected: i.connected,
                six_ghz_possible: i.six_ghz,
                location_consent: c,
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| "[]".into());
        text.push('\n');
        return emit(io, &json_terminal_safe(&text)).map_or_else(|c| c, |()| EXIT_OK);
    }
    let mut rows = vec![[
        "#".to_string(),
        "id".into(),
        "description".into(),
        "state".into(),
        "6 GHz".into(),
        "location".into(),
    ]];
    for (n, (i, c)) in list.iter().zip(&consent).enumerate() {
        rows.push([
            (n + 1).to_string(),
            i.id.clone(),
            i.description.clone(),
            i.state.clone(),
            if i.six_ghz { "possible" } else { "no" }.into(),
            (*c).into(),
        ]);
    }
    if let Err(code) = emit(io, &table(&rows)) {
        return code;
    }
    if consent.contains(&"denied") {
        let _ = writeln!(io.err, "{CONSENT_HINT}");
    }
    EXIT_OK
}

/// Finds `--interface` among the interfaces: an id (case and braces
/// ignored), a description (case ignored) or a 1-based number.
fn find_interface<'a>(list: &'a [IfaceInfo], want: &str) -> Option<&'a IfaceInfo> {
    if let Some(i) = list.iter().find(|i| ids_equal(&i.id, want)) {
        return Some(i);
    }
    if let Some(i) = list
        .iter()
        .find(|i| i.description.eq_ignore_ascii_case(want.trim()))
    {
        return Some(i);
    }
    let n: usize = want.trim().parse().ok()?;
    list.get(n.checked_sub(1)?)
}

// ---------------------------------------------------------------------------
// Scan
// ---------------------------------------------------------------------------

/// What one run prints, and how.
struct Report<'a> {
    a: &'a ScanArgs,
    base: Clock,
    printed: u64,
    last_at: Option<u64>,
    interval_ms: u64,
    iface: String,
}

fn scan(a: &ScanArgs, mut backend: Box<dyn Backend>, io: &mut CliIo<'_>) -> i32 {
    let list = match backend.interfaces() {
        Ok(l) if !l.is_empty() => l,
        _ => {
            let _ = writeln!(io.err, "{NO_ADAPTER}");
            return EXIT_FAILED;
        }
    };
    let iface = match &a.interface {
        Some(want) => match find_interface(&list, want) {
            Some(i) => i.clone(),
            None => {
                let _ = writeln!(
                    io.err,
                    "airring: no Wi-Fi interface named, numbered or with the id {} (see --list-interfaces)",
                    shorten(want)
                );
                return EXIT_FAILED;
            }
        },
        None => match list.iter().find(|i| i.connected).or_else(|| list.first()) {
            Some(i) => i.clone(),
            None => {
                let _ = writeln!(io.err, "{NO_ADAPTER}");
                return EXIT_FAILED;
            }
        },
    };
    let interval_s = a
        .interval
        .unwrap_or_else(|| a.watch.map_or(5, |w| w.clamp(2, 60)));
    let interval = monitor::clamp_interval(Duration::from_secs(interval_s));
    let base = Clock {
        unix_ms: (io.wall_ms)(),
        mono_ms: backend.now_ms(),
    };
    let cfg = MonitorConfig {
        interval,
        interface: Some(iface.id.clone()),
        scan: !a.no_scan,
        ..MonitorConfig::default()
    };
    let wait_s = cfg.wait_timeout.as_secs();
    let (handle, rx) = monitor::start(backend, cfg);
    let mut r = Report {
        a,
        base,
        printed: 0,
        last_at: None,
        interval_ms: u64::try_from(interval.as_millis()).unwrap_or(5000),
        iface: iface.description.clone(),
    };
    let started = Instant::now();
    let code = loop {
        if io.interrupt.load(Ordering::SeqCst) {
            if r.printed == 0 {
                let _ = writeln!(io.err, "airring: interrupted");
            }
            break EXIT_INTERRUPTED;
        }
        if a.watch.is_none() && started.elapsed() > FIRST_RESULT_WAIT {
            let _ = writeln!(io.err, "airring: no scan result in time");
            break EXIT_FAILED;
        }
        let ev = match rx.recv_timeout(POLL) {
            Ok(ev) => ev,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                let _ = writeln!(io.err, "airring: the scan loop ended unexpectedly");
                break EXIT_FAILED;
            }
        };
        match ev {
            Event::Started { active, .. } => r.iface = active.description,
            Event::Snapshot(s) => {
                if r.due(&s) {
                    if let Err(code) = r.print(&s, io) {
                        break code;
                    }
                    if a.watch.is_none() || a.count.is_some_and(|c| r.printed >= c) {
                        break EXIT_OK;
                    }
                }
            }
            Event::Note(n) => {
                let _ = writeln!(
                    io.err,
                    "airring: note: {}",
                    terminal_safe(&note_text(&n, wait_s))
                );
            }
            Event::ConsentDenied => {
                let _ = writeln!(io.err, "airring: {CONSENT_HINT}");
                break EXIT_CONSENT;
            }
            Event::NoAdapter => {
                let _ = writeln!(io.err, "{NO_ADAPTER}");
                break EXIT_FAILED;
            }
            Event::AdapterGone => {
                let _ = writeln!(io.err, "airring: note: the Wi-Fi interface went away");
            }
            Event::Paused(_) => {}
            Event::Stopped => {
                let _ = writeln!(io.err, "airring: the scan loop stopped");
                break EXIT_FAILED;
            }
        }
    };
    drop(handle);
    code
}

/// A note in words.
pub fn note_text(n: &Note, wait_s: u64) -> String {
    match n {
        Note::ScanFailed(code) => format!(
            "Windows reported the scan as failed (reason {code:#x}); the list it already held is shown"
        ),
        Note::ScanTimedOut => format!(
            "the scan did not finish within {wait_s} s; the list Windows already held is shown"
        ),
        Note::ListReadFailed(e) => format!("could not read the network list: {e}"),
        Note::InterfaceChanged => "switched to another Wi-Fi interface".to_string(),
    }
}

/// The note names in the JSON `notes` array.
fn note_names(s: &Snapshot) -> Vec<String> {
    use crate::backend::ScanWait;
    match s.scan {
        ScanWait::Completed => Vec::new(),
        ScanWait::Failed(r) => vec![format!("ScanFailed:{r:#x}"), "FromCache".into()],
        ScanWait::TimedOut => vec!["ScanTimedOut".into(), "FromCache".into()],
        ScanWait::InterfaceGone => vec!["InterfaceGone".into()],
        ScanWait::NotRequested => vec!["NoScan".into(), "FromCache".into()],
    }
}

impl Report<'_> {
    /// Whether a snapshot is due for printing (`--watch` period).
    fn due(&self, s: &Snapshot) -> bool {
        let (Some(w), Some(last)) = (self.a.watch, self.last_at) else {
            return true;
        };
        let period = w.saturating_mul(1000);
        // A clock that went backwards restarts the period.
        s.at_ms < last
            || s.at_ms >= last.saturating_add(period.saturating_sub(self.interval_ms / 2))
    }

    /// The entries to print: band filter, fresh only unless `--all`,
    /// sorted by band, channel, signal (strongest first), BSSID.
    fn rows<'s>(&self, s: &'s Snapshot) -> Vec<&'s Bss> {
        let mut v: Vec<&Bss> = s
            .bss
            .iter()
            .filter(|b| self.a.band.is_none_or(|band| b.band == band))
            .filter(|b| self.a.all || !b.stale)
            .collect();
        // `Reverse`, not negation: an RSSI of `i32::MIN` must not overflow.
        v.sort_by_key(|b| (b.band, b.channel, std::cmp::Reverse(b.rssi_dbm), b.bssid));
        v
    }

    fn clock(&self, at_ms: u64) -> Clock {
        let delta = i64::try_from(at_ms.saturating_sub(self.base.mono_ms)).unwrap_or(0);
        Clock {
            unix_ms: self.base.unix_ms.saturating_add(delta),
            mono_ms: at_ms,
        }
    }

    fn meta(&self, s: &Snapshot) -> ExportMeta {
        ExportMeta {
            tool: format!("airring {VERSION}"),
            interface: self.iface.clone(),
            clock: self.clock(s.at_ms),
            notes: note_names(s),
        }
    }

    /// Writes one report; `Err` carries the exit code of a failed write.
    fn print(&mut self, s: &Snapshot, io: &mut CliIo<'_>) -> Result<(), i32> {
        let first = self.printed == 0;
        let watch = self.a.watch.is_some();
        let text = match (self.a.format, self.a.advice) {
            (Format::Json, true) => {
                let v = advice_json(self, s);
                let text = if watch {
                    serde_json::to_string(&v)
                } else {
                    serde_json::to_string_pretty(&v)
                };
                let mut text = text.unwrap_or_else(|_| "{}".into());
                text.push('\n');
                json_terminal_safe(&text).into_owned()
            }
            (Format::Json, false) => {
                let rows = self.rows(s);
                let doc = export::to_json(&self.meta(s), rows);
                let mut doc = if watch { minify(&doc) } else { doc };
                doc.push('\n');
                json_terminal_safe(&doc).into_owned()
            }
            (Format::Csv, _) => {
                let csv = export::to_csv(self.rows(s), self.clock(s.at_ms));
                if first {
                    csv
                } else {
                    // The header once per run.
                    csv.split_once("\r\n")
                        .map(|(_, rest)| rest.to_string())
                        .unwrap_or_default()
                }
            }
            (Format::Table, advice) => {
                let mut t = String::new();
                if !first {
                    t.push('\n');
                }
                t.push_str(&self.header(s));
                t.push('\n');
                if advice {
                    t.push_str(&advice_table(self, s));
                } else {
                    t.push_str(&bss_table(self, s));
                }
                t
            }
        };
        emit(io, &text)?;
        self.printed += 1;
        self.last_at = Some(s.at_ms);
        Ok(())
    }

    fn header(&self, s: &Snapshot) -> String {
        let shown: Vec<Band> = Band::ALL
            .into_iter()
            .filter(|b| self.a.band.is_none_or(|x| x == *b))
            .collect();
        let per_band: Vec<String> = shown
            .iter()
            .map(|band| {
                let n = s.fresh().filter(|b| b.band == *band).count();
                format!("{} {n}", band.label())
            })
            .collect();
        let total = s.fresh().filter(|b| shown.contains(&b.band)).count();
        let secs = self.clock(s.at_ms).unix_secs(s.at_ms);
        let when = utc_iso(secs).replace('T', " ").replace('Z', " UTC");
        let mut h = format!(
            "{}, {when}: {total} BSSID{} ({})",
            if self.iface.is_empty() {
                Cow::Borrowed("Wi-Fi")
            } else {
                terminal_safe(&self.iface)
            },
            if total == 1 { "" } else { "s" },
            per_band.join(", ")
        );
        if s.from_cache {
            h.push_str(", list from the cache");
        }
        h
    }
}

/// Security as one phrase: "WPA2/WPA3-Personal" for transition modes.
pub fn security_text(b: &Bss) -> String {
    let s = b.security;
    if !s.transition {
        return auth_label(s.auth).to_string();
    }
    match s.auth {
        Auth::Wpa3Personal => "WPA2/WPA3-Personal".into(),
        Auth::Wpa3Enterprise => "WPA2/WPA3-Enterprise".into(),
        Auth::Wpa2Personal => "WPA/WPA2-Personal".into(),
        Auth::Wpa2Enterprise => "WPA/WPA2-Enterprise".into(),
        Auth::Owe => "OWE (transition)".into(),
        other => format!("{} (mixed)", auth_label(other)),
    }
}

/// The first known vendor of each physical AP (built once per report, so
/// the vendor column stays linear in the list size).
fn group_vendors(all: &[Bss]) -> HashMap<ApGroupId, &'static str> {
    let mut m = HashMap::new();
    for b in all {
        if let Some(v) = b.vendor {
            m.entry(b.group).or_insert(v);
        }
    }
    m
}

/// The vendor column: the BSSID's own vendor, else that of its physical
/// AP (a virtual BSSID), else "private" for a locally administered one.
fn vendor_text(b: &Bss, groups: &HashMap<ApGroupId, &'static str>) -> String {
    if let Some(v) = b.vendor.or_else(|| groups.get(&b.group).copied()) {
        return clip(v, VENDOR_CHARS);
    }
    if b.local_admin {
        "private".into()
    } else {
        String::new()
    }
}

fn bss_table(r: &Report<'_>, s: &Snapshot) -> String {
    let mut rows = vec![[
        String::new(),
        "dBm".to_string(),
        "SSID".into(),
        "BSSID".into(),
        "vendor".into(),
        "band".into(),
        "ch/width".into(),
        "security".into(),
        "generation".into(),
    ]];
    let mut marks = (false, false);
    let groups = group_vendors(&s.bss);
    for b in r.rows(s) {
        let mark = if b.connected {
            marks.0 = true;
            "*"
        } else if b.stale {
            marks.1 = true;
            "~"
        } else {
            ""
        };
        rows.push([
            mark.into(),
            b.rssi_dbm.to_string(),
            b.ssid_or("‹hidden›").to_string(),
            b.bssid.to_string(),
            vendor_text(b, &groups),
            band_label(b.band).into(),
            format!(
                "{}/{}",
                b.channel,
                if b.width_known {
                    width_label(b.width)
                } else {
                    "?"
                }
            ),
            security_text(b),
            generation_label(b.generation).into(),
        ]);
    }
    let mut t = table(&rows);
    let mut legend = Vec::new();
    if marks.0 {
        legend.push("* connected");
    }
    if marks.1 {
        legend.push("~ not heard in the latest scan");
    }
    if !legend.is_empty() {
        t.push_str(&legend.join(", "));
        t.push('\n');
    }
    t
}

// ---------------------------------------------------------------------------
// Advice
// ---------------------------------------------------------------------------

/// "1 weak network overlaps" / "3 weak networks overlap".
fn overlap(n: u16, what: &str) -> String {
    if n == 1 {
        format!("1 {what}network overlaps")
    } else {
        format!("{n} {what}networks overlap")
    }
}

/// The reason of a candidate in English.
pub fn reason_text(r: &Reason) -> String {
    match *r {
        Reason::Free => "no network heard here".into(),
        Reason::OnlyWeak { count } => format!("only {}", overlap(count, "weak ")),
        Reason::Strong { strong, total } if strong >= total => overlap(strong, "strong "),
        Reason::Strong { strong, total } => {
            format!("{}, {strong} of them strong", overlap(total, ""))
        }
        Reason::Busy { utilization_pct } => {
            format!("an access point on it reports {utilization_pct}% airtime in use")
        }
        Reason::Overlap { total } => format!("{} at medium signal", overlap(total, "")),
    }
}

/// The verdict for the own network in English (`None` when there is
/// nothing to say: not connected).
pub fn verdict_text(v: &Verdict, own: Option<&BandAdvice>) -> Option<String> {
    let own_channel = own.and_then(|b| b.current);
    match *v {
        Verdict::Fine => Some(match own_channel {
            Some(c) => format!("Your channel {c} is fine: no listed channel is clearly quieter."),
            None => "Your channel is fine.".into(),
        }),
        Verdict::Better { channel, width, .. } => {
            let caveat = own
                .and_then(|b| {
                    b.candidates
                        .iter()
                        .find(|c| c.channel == channel && c.width == width)
                })
                .map(|c| {
                    let mut v = Vec::new();
                    if c.dfs {
                        v.push(" (DFS: radar detection may move the router off it)");
                    }
                    if c.limited_clients {
                        v.push(" (some devices set to US rules cannot use it)");
                    }
                    v.concat()
                })
                .unwrap_or_default();
            Some(format!(
                "Channel {channel} ({} MHz) would be quieter{caveat}: switch it in the router's Wi-Fi settings.",
                width_label(width)
            ))
        }
        Verdict::Unknown => Some("Connected, but the own network is not in the list.".into()),
        Verdict::NotConnected => None,
    }
}

/// The candidates shown for a band: the top ones (every one with
/// `--all`), plus the current channel if it is further down.
fn shown(r: &Report<'_>, b: &BandAdvice) -> Vec<(usize, Candidate)> {
    let ranked: Vec<(usize, Candidate)> = b.candidates.iter().cloned().enumerate().collect();
    if r.a.all {
        return ranked;
    }
    let mut v: Vec<(usize, Candidate)> = ranked.iter().take(ADVICE_TOP).cloned().collect();
    if let Some(cur) = ranked.iter().skip(ADVICE_TOP).find(|(_, c)| c.current) {
        v.push(cur.clone());
    }
    v
}

fn bands<'s>(r: &Report<'_>, s: &'s Snapshot) -> Vec<&'s BandAdvice> {
    s.advice
        .bands
        .iter()
        .filter(|b| r.a.band.is_none_or(|band| b.band == band))
        .collect()
}

fn score(c: &Candidate) -> f64 {
    (f64::from(c.score) * 1000.0).round() / 1000.0
}

fn advice_table(r: &Report<'_>, s: &Snapshot) -> String {
    let mut t = String::new();
    if let Some(v) = verdict_text(&s.advice.verdict, s.advice.own_band()) {
        t.push('\n');
        t.push_str(&v);
        t.push('\n');
    }
    for b in bands(r, s) {
        t.push('\n');
        t.push_str(b.band.label());
        if let Some(c) = b.current {
            t.push_str(&format!(" (connected on channel {c})"));
        }
        t.push('\n');
        let mut rows = vec![[
            "#".to_string(),
            "channel".into(),
            "width".into(),
            "center".into(),
            "score".into(),
            "flags".into(),
            "reason".into(),
        ]];
        for (i, c) in shown(r, b) {
            let mut flags = Vec::new();
            if c.current {
                flags.push("current");
            }
            if c.dfs {
                flags.push("DFS");
            }
            if c.alt_plan {
                flags.push("1/5/9/13 plan");
            }
            if c.limited_clients {
                flags.push("limited clients");
            }
            if c.psc {
                flags.push("PSC");
            }
            rows.push([
                (i + 1).to_string(),
                c.channel.to_string(),
                format!("{} MHz", width_label(c.width)),
                c.center.to_string(),
                format!("{:.2}", score(&c)),
                flags.join(", "),
                reason_text(&c.reason),
            ]);
        }
        t.push_str(&table(&rows));
    }
    t.push_str(
        "\nLower score is better: the sum of the overlapping networks weighted by their signal.\n\
         An estimate from what this adapter hears; the router may hear other networks.\n",
    );
    t
}

/// One channel option in `--advice --json`.
#[derive(Serialize)]
struct CandidateJson {
    rank: usize,
    channel: u16,
    center: u16,
    width: &'static str,
    score: f64,
    overlapping: u16,
    strong: u16,
    dfs: bool,
    alt_plan: bool,
    limited_clients: bool,
    psc: bool,
    current: bool,
    reason: Reason,
    reason_text: String,
}

/// One band in `--advice --json`.
#[derive(Serialize)]
struct BandJson {
    band: &'static str,
    /// The width ranked first.
    width: &'static str,
    current: Option<u16>,
    /// The own network's score as it is.
    current_score: Option<f64>,
    alt_plan: bool,
    candidates: Vec<CandidateJson>,
}

/// The `--advice --json` document (schema 1, like the export).
#[derive(Serialize)]
struct AdviceDoc {
    schema: u32,
    tool: String,
    exported: i64,
    interface: String,
    notes: Vec<String>,
    verdict: Verdict,
    verdict_text: Option<String>,
    advice: Vec<BandJson>,
}

fn advice_json(r: &Report<'_>, s: &Snapshot) -> AdviceDoc {
    let meta = r.meta(s);
    let advice = bands(r, s)
        .into_iter()
        .map(|b| BandJson {
            band: band_label(b.band),
            width: width_label(b.width),
            current: b.current,
            current_score: b.own.as_ref().map(score),
            alt_plan: b.alt_plan,
            candidates: shown(r, b)
                .into_iter()
                .map(|(i, c)| CandidateJson {
                    rank: i + 1,
                    channel: c.channel,
                    center: c.center,
                    width: width_label(c.width),
                    score: score(&c),
                    overlapping: c.overlapping,
                    strong: c.strong,
                    dfs: c.dfs,
                    alt_plan: c.alt_plan,
                    limited_clients: c.limited_clients,
                    psc: c.psc,
                    current: c.current,
                    reason: c.reason,
                    reason_text: reason_text(&c.reason),
                })
                .collect(),
        })
        .collect();
    AdviceDoc {
        schema: export::SCHEMA,
        exported: meta.clock.unix_secs(meta.clock.mono_ms),
        tool: meta.tool,
        interface: meta.interface,
        notes: meta.notes,
        verdict: s.advice.verdict,
        verdict_text: verdict_text(&s.advice.verdict, s.advice.own_band()),
        advice,
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// JSON without the whitespace between tokens (strings are kept as they
/// are), so a pretty document becomes one line.
pub fn minify(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let (mut in_str, mut esc) = (false, false);
    for ch in json.chars() {
        if in_str {
            out.push(ch);
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
        } else if ch == '"' {
            in_str = true;
            out.push(ch);
        } else if !ch.is_whitespace() {
            out.push(ch);
        }
    }
    out
}

/// Terminal columns of `c`: 0 for combining marks and other zero-width
/// characters, 2 for East Asian wide and fullwidth characters and emoji,
/// else 1. A small table of the common ranges (no Unicode tables are
/// linked in); a terminal may still disagree on rare characters.
fn char_width(c: char) -> usize {
    match u32::from(c) {
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x0591..=0x05BD
        | 0x0610..=0x061A
        | 0x064B..=0x065F
        | 0x0E31
        | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x200B..=0x200F
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0xFE20..=0xFE2F
        | 0xFEFF
        | 0xE0100..=0xE01EF => 0,
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x1FA70..=0x1FAFF
        | 0x20000..=0x2FFFD
        | 0x30000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Terminal columns of `s` (see [`char_width`]).
fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// `s` cut to `max` characters with an ellipsis.
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Whether a terminal could act on `c` or a reader be misled by it:
/// control characters (C0, DEL, C1), bidi controls, zero-width
/// characters, the line and paragraph separators and the BOM.
fn unsafe_for_terminal(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}'
                | '\u{061C}'
                | '\u{FEFF}'
        )
}

/// `s` with every character of [`unsafe_for_terminal`] written as a
/// visible `\u{XXXX}` escape (borrowed when there is none).
pub fn terminal_safe(s: &str) -> Cow<'_, str> {
    if !s.chars().any(unsafe_for_terminal) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if unsafe_for_terminal(c) {
            // Writing into a String cannot fail.
            let _ = write!(out, "\\u{{{:X}}}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// JSON text with every character of [`unsafe_for_terminal`] that
/// `serde_json` leaves as it is (DEL, C1 controls, bidi and zero-width
/// characters; it escapes the C0 controls itself) written as a `\uXXXX`
/// escape. Outside strings serde's output is ASCII without controls other
/// than the line breaks of the pretty form, which are kept, so the result
/// is the same JSON value.
pub fn json_terminal_safe(json: &str) -> Cow<'_, str> {
    let bad = |c: char| c != '\n' && unsafe_for_terminal(c);
    if !json.chars().any(bad) {
        return Cow::Borrowed(json);
    }
    let mut out = String::with_capacity(json.len() + 16);
    for c in json.chars() {
        if bad(c) {
            // Every such character is in the BMP: one \uXXXX escape.
            let _ = write!(out, "\\u{:04x}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

/// Aligned columns; every cell goes through [`terminal_safe`].
fn table<const N: usize>(rows: &[[String; N]]) -> String {
    let rows: Vec<Vec<Cow<'_, str>>> = rows
        .iter()
        .map(|r| r.iter().map(|c| terminal_safe(c)).collect())
        .collect();
    let mut widths = [0usize; N];
    for r in &rows {
        for (w, c) in widths.iter_mut().zip(r) {
            *w = (*w).max(display_width(c));
        }
    }
    let mut out = String::new();
    for r in &rows {
        let mut line = String::new();
        for (i, (c, w)) in r.iter().zip(widths).enumerate() {
            if i > 0 {
                line.push_str("  ");
            }
            line.push_str(c);
            let pad = w.saturating_sub(display_width(c));
            line.extend(std::iter::repeat_n(' ', pad));
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parses_options() {
        let Command::Scan(a) = parse_args(&args(
            "--cli --json --interface=2 --band 5GHz --watch 10 --count 3 --interval=4 --all --no-scan --demo",
        ))
        .unwrap() else {
            panic!("not a scan")
        };
        assert_eq!(a.format, Format::Json);
        assert_eq!(a.interface.as_deref(), Some("2"));
        assert_eq!(a.band, Some(Band::G5));
        assert_eq!((a.watch, a.count, a.interval), (Some(10), Some(3), Some(4)));
        assert!(a.all && a.no_scan && a.demo && !a.advice);
        assert_eq!(parse_args(&args("-h --json")).unwrap(), Command::Help);
        assert_eq!(parse_args(&args("--version")).unwrap(), Command::Version);
        assert_eq!(
            parse_args(&args("--list-interfaces --json")).unwrap(),
            Command::ListInterfaces {
                json: true,
                demo: false
            }
        );
        let Command::Scan(a) = parse_args(&["--band".into(), " 2.4 GHz".into()]).unwrap() else {
            panic!()
        };
        assert_eq!(a.band, Some(Band::G2_4));
        let Command::Scan(a) = parse_args(&args("--band 2.4 --advice")).unwrap() else {
            panic!()
        };
        assert_eq!(
            (a.band, a.advice, a.format),
            (Some(Band::G2_4), true, Format::Table)
        );
    }

    #[test]
    fn rejects_bad_usage() {
        for bad in [
            "--json --csv",
            "--band 3",
            "--watch 1",
            "--watch x",
            "--interval 61",
            "--interval",
            "--count 2",
            "--csv --advice",
            "--list-interfaces --advice",
            "--frobnicate",
            "stray",
            "--json=yes",
            "--interface= ",
            "--list-interfaces --interface 1",
            "--list-interfaces --no-scan",
            "--list-interfaces --all",
            "--list-interfaces --interval 5",
        ] {
            assert!(parse_args(&args(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn minify_keeps_strings() {
        let doc = "{\n  \"a b\": \"x \\\" y\",\n  \"c\": [ 1, 2 ]\n}";
        assert_eq!(minify(doc), "{\"a b\":\"x \\\" y\",\"c\":[1,2]}");
    }

    #[test]
    fn reasons_read_naturally() {
        let t = |r| reason_text(&r);
        assert_eq!(t(Reason::Free), "no network heard here");
        assert_eq!(
            t(Reason::OnlyWeak { count: 1 }),
            "only 1 weak network overlaps"
        );
        assert_eq!(
            t(Reason::OnlyWeak { count: 3 }),
            "only 3 weak networks overlap"
        );
        assert_eq!(
            t(Reason::Strong {
                strong: 2,
                total: 2
            }),
            "2 strong networks overlap"
        );
        assert_eq!(
            t(Reason::Strong {
                strong: 1,
                total: 4
            }),
            "4 networks overlap, 1 of them strong"
        );
        assert_eq!(
            t(Reason::Overlap { total: 1 }),
            "1 network overlaps at medium signal"
        );
        assert!(
            t(Reason::Busy {
                utilization_pct: 73
            })
            .contains("73%")
        );
    }

    #[test]
    fn table_aligns() {
        let t = table(&[["a".to_string(), "bb".into()], ["ccc".into(), "d".into()]]);
        assert_eq!(t, "a    bb\nccc  d\n");
        // Wide characters take two columns, combining marks none.
        let t = table(&[
            ["日本".to_string(), "x".into()],
            ["e\u{301}tage".into(), "y".into()],
            ["abcd".into(), "z".into()],
        ]);
        assert_eq!(t, "日本   x\ne\u{301}tage  y\nabcd   z\n");
        assert_eq!(display_width("🙂 Wi-Fi"), 8);
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(clip("abcd", 4), "abcd");
    }
}
