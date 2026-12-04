//! AirRing: a Wi-Fi analyzer that draws the airspace as a ring of channels
//! (GUI entry point).
//!
//! ```text
//! airring.exe                    watch the Wi-Fi airspace
//! airring.exe --cli [options]    headless scan (airring-engine's CLI)
//! airring.exe --demo[=STATE]     the simulated demo airspace (no Wi-Fi calls);
//!                                STATE: consent-denied | no-adapter | gone
//!                                       | crowded | no-6ghz
//! airring.exe --demo --script "CMDS"
//!                                UI test harness (see harness.rs)
//! airring.exe --demo --script-file F
//!                                same, commands read from a file
//! airring.exe --live --script-file F
//!                                a scripted run on the real adapter
//!                                (development; the log is redacted)
//! ```
//!
//! Module map: [`app`] (state, frame loop, actions, the scan loop),
//! [`model`] (the airspace view), [`ring`] (the channel ring),
//! [`ap_table`], [`history_view`], [`advice_view`], [`panels`],
//! [`dialogs`], [`widgets`] (UI), [`theme`] and [`colors`] (look),
//! [`i18n`] (all strings), [`settings`] (persisted), [`harness`] (scripted
//! tests), [`console`] (console for `--cli`), [`support`], and the seam
//! to the OS: [`platform`] (links and settings pages through
//! `airring-win`).
//!
//! `--cli` is routed to `airring_engine::run_cli` before any window is
//! created; everything else starts the GUI.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod actions;
mod advice_view;
mod ap_table;
mod app;
mod colors;
mod console;
mod dialogs;
mod harness;
mod history_view;
mod i18n;
mod icon_art;
mod model;
mod panels;
mod platform;
mod ring;
mod settings;
mod support;
mod theme;
mod widgets;

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

use app::DemoMode;

#[derive(Debug, Default)]
struct Args {
    opts: app::Options,
    help: bool,
}

fn parse_args(args: impl Iterator<Item = std::ffi::OsString>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut it = args.peekable();
    while let Some(a) = it.next() {
        let s = a.to_string_lossy().to_string();
        match s.as_str() {
            "--help" | "-h" | "/?" => out.help = true,
            "--demo" => out.opts.demo = Some(DemoMode::Normal),
            "--live" => out.opts.live = true,
            "--script" => {
                let v = it.next().ok_or("--script needs a command list")?;
                out.opts.script = Some(v.to_string_lossy().into_owned());
            }
            "--script-file" => {
                let f = it.next().ok_or("--script-file needs a path")?;
                let text = std::fs::read_to_string(&f)
                    .map_err(|e| format!("{}: {e}", f.to_string_lossy()))?;
                out.opts.script = Some(text);
            }
            _ if s.starts_with("--demo=") => {
                let v = &s["--demo=".len()..];
                out.opts.demo = Some(
                    DemoMode::from_key(v)
                        .ok_or_else(|| format!("--demo: unknown state \"{v}\""))?,
                );
            }
            _ if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ => return Err(format!("unexpected argument {s}")),
        }
    }
    if out.opts.live && (out.opts.script.is_none() || out.opts.demo.is_some()) {
        return Err("--live is for scripted runs on the real adapter: \
            it needs --script or --script-file and no --demo"
            .into());
    }
    if out.opts.script.is_some() && out.opts.demo.is_none() && !out.opts.live {
        // Scripted runs touch the real Wi-Fi adapter only when asked to.
        return Err("--script and --script-file need --demo (or --live)".into());
    }
    Ok(out)
}

const HELP: &str = "AirRing - a Wi-Fi analyzer that draws the airspace as a ring

usage: airring.exe                     watch the Wi-Fi airspace
       airring.exe --cli ...           headless scan; airring.exe --cli --help
       airring.exe --demo[=STATE]      the simulated demo airspace (no Wi-Fi
                                       calls); STATE: consent-denied,
                                       no-adapter, gone, crowded,
                                       no-6ghz
       airring.exe --demo --script \"CMDS\" | --script-file FILE
                                       UI test harness
       airring.exe --live --script-file FILE
                                       a scripted run on the real adapter
                                       (development; redacted log)";

/// GPU setup, as in RingScan: a 2D view needs no discrete GPU, so prefer the
/// low-power adapter and ask wgpu's allocator for small memory blocks.
/// `WGPU_POWER_PREF` still overrides the adapter choice. On Windows only
/// the DX12 backend is compiled in; DX12 falls back to the WARP software
/// adapter on machines without a usable GPU.
fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
    use eframe::wgpu;
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.power_preference =
        wgpu::PowerPreference::from_env().unwrap_or(wgpu::PowerPreference::LowPower);
    let base = Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..base(adapter)
    });
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

/// `%TEMP%\airring-dev\script-state.ron`: scripted runs keep their
/// settings and window state there instead of the user's real profile
/// (eframe's `persistence_path` is the RON file itself).
fn script_state_file() -> PathBuf {
    std::env::temp_dir()
        .join("airring-dev")
        .join("script-state.ron")
}

/// `%TEMP%\airring-crash.txt`: where the panic hook writes its note.
fn crash_file() -> PathBuf {
    std::env::temp_dir().join("airring-crash.txt")
}

/// What a crash note says instead of a formatted panic message.
const MESSAGE_WITHHELD: &str = "(message withheld: it may name networks)";

/// The text of a crash note: version, thread, location and message only
/// (no paths beyond the source file, nothing about the airspace).
///
/// Only a constant message (a `&'static str` payload, such as
/// `panic!("literal")` or `unwrap()` on `None`) is written. A formatted
/// one (`String` payload) can quote runtime text: a str slicing panic
/// repeats part of the string, and a `format!` message may carry an SSID
/// or a BSSID, so it is withheld.
fn crash_note(info: &std::panic::PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let msg = match payload.downcast_ref::<&str>() {
        Some(s) => (*s).to_string(),
        None if payload.is::<String>() => MESSAGE_WITHHELD.to_string(),
        None => "(no message)".to_string(),
    };
    let loc = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_default();
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    format!(
        "AirRing {} crashed (thread {thread}) at {loc}:\n{msg}\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// The release build aborts on a panic (`panic = "abort"`): leave a short
/// note in `%TEMP%` first (local only, never sent anywhere), then let the
/// default hook print to stderr.
fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = std::fs::write(crash_file(), crash_note(info));
        default(info);
    }));
}

fn main() -> eframe::Result {
    install_panic_hook();
    airring_win::disable_error_dialogs();
    let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if raw.iter().any(|a| a == "--cli") {
        let console = console::attach();
        let args: Vec<String> = raw
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let code = airring_engine::run_cli(&args);
        console.finish();
        std::process::exit(code);
    }
    let args = match parse_args(raw.into_iter()) {
        Ok(a) => a,
        Err(e) => {
            let console = console::attach();
            // Write errors (a closed pipe) are ignored: `eprintln!` and
            // `println!` would panic on them.
            let _ = writeln!(std::io::stderr(), "airring: {e}\n\n{HELP}");
            console.finish();
            std::process::exit(2);
        }
    };
    if args.help {
        let console = console::attach();
        let _ = writeln!(std::io::stdout(), "{HELP}");
        console.finish();
        return Ok(());
    }
    let scripted = args.opts.script.is_some();
    // AIRRING_KEEP_STATE=1 keeps the scripted runs' state file between
    // runs (and loads/saves settings there) to test persistence.
    let keep_state = scripted && std::env::var_os("AIRRING_KEEP_STATE").is_some();
    let icon = egui::IconData {
        rgba: icon_art::render(64),
        width: 64,
        height: 64,
    };
    let viewport = egui::ViewportBuilder::default()
        .with_title("AirRing")
        .with_app_id("AirRing")
        .with_inner_size([1360.0, 840.0])
        .with_min_inner_size([820.0, 560.0])
        .with_icon(Arc::new(icon));
    let mut native = eframe::NativeOptions {
        viewport,
        multisampling: 4,
        centered: true,
        persist_window: !scripted || keep_state,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    if scripted {
        let file = script_state_file();
        if !keep_state {
            // Start every scripted run from the same (default) state.
            let _ = std::fs::remove_file(&file);
        }
        native.persistence_path = Some(file);
    }
    let mut opts = args.opts;
    opts.keep_state = keep_state;
    let result = eframe::run_native(
        "AirRing",
        native,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, opts)))),
    );
    if let Err(e) = &result {
        // A GUI-subsystem program has no visible stderr: say it in a box
        // (e.g. no usable Direct3D 12 adapter, not even WARP).
        fatal_message(&format!("AirRing could not start:\n\n{e}"));
    }
    result
}

/// Shows a modal error message box (Windows) or prints to stderr.
fn fatal_message(text: &str) {
    let _ = writeln!(std::io::stderr(), "airring: {text}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(text), wide("AirRing"));
        // SAFETY: NUL-terminated UTF-16 strings, no owner window.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(v: &[&str]) -> Result<Args, String> {
        parse_args(v.iter().map(std::ffi::OsString::from))
    }

    #[test]
    fn args() {
        let a = parse(&["--demo", "--script", "quit"]).unwrap();
        assert_eq!(a.opts.demo, Some(DemoMode::Normal));
        assert_eq!(a.opts.script.as_deref(), Some("quit"));
        for (arg, mode) in [
            ("--demo=consent-denied", DemoMode::ConsentDenied),
            ("--demo=no-adapter", DemoMode::NoAdapter),
            ("--demo=gone", DemoMode::Gone),
            ("--demo=normal", DemoMode::Normal),
            ("--demo=crowded", DemoMode::Crowded),
            ("--demo=no-6ghz", DemoMode::No6Ghz),
        ] {
            assert_eq!(parse(&[arg]).unwrap().opts.demo, Some(mode));
        }
        assert!(parse(&["--demo=wide"]).is_err());
        assert!(parse(&["--bogus"]).is_err());
        assert!(parse(&["wlan0"]).is_err());
        assert!(parse(&["--script"]).is_err());
        // Scripts only with the simulator, or explicitly live.
        assert!(parse(&["--script", "quit"]).is_err());
        let a = parse(&["--live", "--script", "quit"]).unwrap();
        assert!(a.opts.live && a.opts.demo.is_none());
        assert!(parse(&["--live"]).is_err());
        assert!(parse(&["--live", "--demo", "--script", "quit"]).is_err());
        assert!(!parse(&["--demo", "--script", "quit"]).unwrap().opts.live);
        assert!(parse(&["/?"]).unwrap().help);
        assert!(parse(&[]).unwrap().opts.demo.is_none());
    }

    #[test]
    fn crash_notes_name_the_place() {
        let prev = std::panic::take_hook();
        let note = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let n2 = std::sync::Arc::clone(&note);
        std::panic::set_hook(Box::new(move |info| {
            *n2.lock().unwrap() = crash_note(info);
        }));
        let take = || std::mem::take(&mut *note.lock().unwrap());
        // A constant message is kept, with the place.
        let _ = std::panic::catch_unwind(|| panic!("boom"));
        let constant = take();
        // A formatted one may quote an SSID: withheld.
        let ssid = "Kitchen-5G";
        let _ = std::panic::catch_unwind(|| panic!("no channel for {ssid}"));
        let formatted = take();
        // So is a str slicing panic, which quotes the string.
        let name = String::from("Привіт-мережа");
        let _ = std::panic::catch_unwind(|| name[..1].len());
        let sliced = take();
        std::panic::set_hook(prev);
        assert!(constant.starts_with("AirRing "), "{constant}");
        assert!(constant.contains("boom"), "{constant}");
        assert!(constant.contains("main.rs:"), "{constant}");
        assert!(formatted.contains("main.rs:"), "{formatted}");
        for note in [&formatted, &sliced] {
            assert!(note.starts_with("AirRing "), "{note}");
            assert!(note.contains(MESSAGE_WITHHELD), "{note}");
            assert!(
                !note.contains("Kitchen") && !note.contains("Привіт"),
                "{note}"
            );
        }
        assert!(crash_file().ends_with("airring-crash.txt"));
    }
}
