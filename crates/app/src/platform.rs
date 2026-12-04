//! Platform seam: every OS action the UI performs other than reading the
//! Wi-Fi adapter (which goes through `airring-engine`) passes through this
//! module, a thin layer over `airring-win`.
//!
//! * [`ui_lang_ukrainian`], [`animations_enabled`]: Windows settings read
//!   once;
//! * [`open_url`]: an `https://` link from a fixed allowlist (the Support
//!   dialog, the project page, Microsoft's page on location consent) in
//!   the default browser;
//! * [`open_location_settings`]: Settings > Privacy & security > Location
//!   (the consent screen's button); it only shows the page;
//! * [`on_shell_thread`]: shell calls run on one long-lived thread with a
//!   message loop (RingScan's shell thread), never on the UI thread;
//! * [`local_time`]: dates as Explorer shows them;
//! * [`save_file_dialog`]: the export dialog (`rfd`).
//!
//! Scripted runs never call any of the launchers: the app records what
//! would have run (see `app/apply.rs`). Off Windows the `airring-win`
//! calls return `Unsupported` errors, so the crate still builds and its
//! unit tests run on Linux.

use std::io;
use std::path::PathBuf;

/// Whether Windows' "Animation effects" setting is on (read once per run;
/// always on elsewhere).
pub fn animations_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(airring_win::process::client_area_animation)
}

/// Is the Windows display language Ukrainian (`GetUserDefaultUILanguage`)?
pub fn ui_lang_ukrainian() -> bool {
    airring_win::ui_lang_ukrainian()
}

/// The links the app may open: `https://` and one of these prefixes.
pub const URL_ALLOWLIST: [&str; 4] = [
    "https://send.monobank.ua/jar/",
    "https://github.com/dimanester/",
    "https://learn.microsoft.com/windows/",
    "https://learn.microsoft.com/en-us/windows/",
];

/// The project page.
pub const PROJECT_URL: &str = "https://github.com/dimanester/airring";

/// Microsoft's page on the location consent of Wi-Fi APIs.
pub const CONSENT_DOC_URL: &str =
    "https://learn.microsoft.com/windows/win32/nativewifi/wi-fi-access-location-changes";

/// Opens an `https://` link in the default browser. Run it on the shell
/// thread; anything not on [`URL_ALLOWLIST`] is refused.
pub fn open_url(url: &str) -> io::Result<()> {
    if !url_allowed(url) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only allowlisted https links are opened",
        ));
    }
    airring_win::shell::open_url(url)
}

/// On the allowlist, longer than its prefix, no whitespace, control
/// characters or quotes (nothing that could pass as a second argument).
pub fn url_allowed(url: &str) -> bool {
    URL_ALLOWLIST
        .iter()
        .any(|p| url.len() > p.len() && url.starts_with(p))
        && !url.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>' | '|' | '^')
        })
}

/// Opens Settings > Privacy & security > Location (shell thread). Shows
/// the page only; nothing is changed.
pub fn open_location_settings() -> io::Result<()> {
    airring_win::wlan::open_location_settings()
}

/// Shows the native "Save as" dialog for an export and blocks until it
/// closes; run it on a background thread. `ext` is `csv` or `json`.
pub fn save_file_dialog(title: &str, file_name: &str, ext: &str, filter: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        rfd::FileDialog::new()
            .set_title(title)
            .set_file_name(file_name)
            .add_filter(filter, &[ext])
            .save_file()
    }
    #[cfg(not(windows))]
    {
        let _ = (title, file_name, ext, filter);
        None
    }
}

/// `unix` (seconds since 1970 UTC) as local wall-clock seconds since 1970,
/// for showing dates the way Explorer does: the time zone and the daylight
/// saving rules that applied on that date (`SystemTimeToTzSpecificLocalTimeEx`
/// with the dynamic time zone read once at the first call). Unchanged off
/// Windows or where the conversion fails.
pub fn local_time(unix: i64) -> i64 {
    #[cfg(windows)]
    {
        unix + local_offset::get(unix).unwrap_or(0)
    }
    #[cfg(not(windows))]
    {
        unix
    }
}

#[cfg(windows)]
mod local_offset {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{
        DYNAMIC_TIME_ZONE_INFORMATION, FileTimeToSystemTime, GetDynamicTimeZoneInformation,
        SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx,
    };

    /// Seconds from 1601-01-01 (FILETIME epoch) to 1970-01-01.
    const EPOCH_DIFF: i64 = 11_644_473_600;
    const TICKS: i64 = 10_000_000;
    /// Cached offsets (per minute: zone offsets and their changes fall on
    /// whole minutes); a details list asks for the same rows every frame.
    const CACHE_MAX: usize = 16_384;

    thread_local! {
        static CACHE: RefCell<HashMap<i64, i64>> = RefCell::new(HashMap::new());
    }

    fn zone() -> Option<&'static DYNAMIC_TIME_ZONE_INFORMATION> {
        static ZONE: OnceLock<Option<DYNAMIC_TIME_ZONE_INFORMATION>> = OnceLock::new();
        ZONE.get_or_init(|| {
            // SAFETY: plain C struct, all zero is a valid value.
            let mut tz: DYNAMIC_TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: `tz` is a valid out pointer.
            let id = unsafe { GetDynamicTimeZoneInformation(&mut tz) };
            (id != u32::MAX).then_some(tz)
        })
        .as_ref()
    }

    /// Local time minus UTC at `unix`, in seconds.
    pub fn get(unix: i64) -> Option<i64> {
        let minute = unix.div_euclid(60);
        if let Some(off) = CACHE.with(|c| c.borrow().get(&minute).copied()) {
            return Some(off);
        }
        let off = compute(minute * 60)?;
        CACHE.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= CACHE_MAX {
                c.clear();
            }
            c.insert(minute, off);
        });
        Some(off)
    }

    fn compute(unix: i64) -> Option<i64> {
        let ticks = unix.checked_add(EPOCH_DIFF)?.checked_mul(TICKS)?;
        let ticks = u64::try_from(ticks).ok()?;
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        // SAFETY: plain C structs; every pointer is valid for the call.
        unsafe {
            let mut utc: SYSTEMTIME = std::mem::zeroed();
            let mut local: SYSTEMTIME = std::mem::zeroed();
            let mut local_ft: FILETIME = std::mem::zeroed();
            if FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTimeEx(zone()?, &utc, &mut local) == 0
                || SystemTimeToFileTime(&local, &mut local_ft) == 0
            {
                return None;
            }
            let local_ticks =
                (u64::from(local_ft.dwHighDateTime) << 32) | u64::from(local_ft.dwLowDateTime);
            Some((local_ticks as i64 - ticks as i64) / TICKS)
        }
    }
}

/// A job for the shell thread.
type Job = Box<dyn FnOnce() + Send>;

/// Runs `job` on the shell thread (see the module docs), in order with the
/// jobs queued before it. Returns false if the thread could not be started
/// (the job did not run).
pub fn on_shell_thread(job: impl FnOnce() + Send + 'static) -> bool {
    shell_thread::submit(Box::new(job))
}

#[cfg(windows)]
mod shell_thread {
    use std::sync::{OnceLock, mpsc};

    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
        TranslateMessage, WM_APP, WM_USER,
    };

    use super::Job;

    /// Thread message that says "jobs are waiting".
    const WM_JOBS: u32 = WM_APP + 1;

    struct Worker {
        tx: mpsc::Sender<Job>,
        thread_id: u32,
    }

    static WORKER: OnceLock<Option<Worker>> = OnceLock::new();

    fn start() -> Option<Worker> {
        let (tx, rx) = mpsc::channel::<Job>();
        let (id_tx, id_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("airring-shell".into())
            .spawn(move || {
                // SAFETY: MSG is a plain C struct; all zero is valid.
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                // SAFETY: plain FFI call with a valid MSG out-pointer. This
                // first PeekMessage creates the thread's message queue, so
                // posts made after the id is announced cannot get lost.
                unsafe {
                    PeekMessageW(
                        &mut msg,
                        std::ptr::null_mut(),
                        WM_USER,
                        WM_USER,
                        PM_NOREMOVE,
                    )
                };
                // SAFETY: plain FFI call without arguments.
                let _ = id_tx.send(unsafe { GetCurrentThreadId() });
                loop {
                    // Jobs first: a modal loop inside a previous job may have
                    // swallowed the WM_JOBS that announced them.
                    while let Ok(job) = rx.try_recv() {
                        job();
                    }
                    // SAFETY: as above.
                    let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
                    if got == 0 || got == -1 {
                        return;
                    }
                    if msg.hwnd.is_null() && msg.message == WM_JOBS {
                        continue;
                    }
                    // SAFETY: dispatching a message this thread received.
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            })
            .ok()?;
        let thread_id = id_rx.recv().ok()?;
        Some(Worker { tx, thread_id })
    }

    pub(super) fn submit(job: Job) -> bool {
        let Some(w) = WORKER.get_or_init(start) else {
            return false;
        };
        if w.tx.send(job).is_err() {
            return false;
        }
        // SAFETY: posting a thread message to a thread with a queue. If the
        // post fails, the job still runs with the next one.
        unsafe { PostThreadMessageW(w.thread_id, WM_JOBS, 0, 0) };
        true
    }
}

#[cfg(not(windows))]
mod shell_thread {
    use std::sync::{Mutex, OnceLock, mpsc};

    use super::Job;

    /// No shell off Windows: one worker thread runs the jobs in order.
    pub(super) fn submit(job: Job) -> bool {
        static TX: OnceLock<Option<Mutex<mpsc::Sender<Job>>>> = OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<Job>();
            std::thread::Builder::new()
                .name("airring-shell".into())
                .spawn(move || {
                    while let Ok(job) = rx.recv() {
                        job();
                    }
                })
                .ok()
                .map(|_| Mutex::new(tx))
        });
        tx.as_ref()
            .and_then(|m| m.lock().ok())
            .is_some_and(|tx| tx.send(job).is_ok())
    }
}

/// What a finished shell call was, for the app to react to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellCall {
    /// A link ([`open_url`]).
    OpenLink,
    /// The location settings page.
    LocationSettings,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allowlisted_https_links_open() {
        for ok in [
            crate::support::JAR_URL,
            crate::support::DONATE_URL,
            PROJECT_URL,
            CONSENT_DOC_URL,
        ] {
            assert!(url_allowed(ok), "{ok}");
        }
        for bad in [
            "http://github.com/dimanester/airring",
            "https://github.com/dimanester/",
            "https://github.com/someone-else/x",
            "https://github.com/dimanester/a b",
            "https://github.com/dimanester/a\"b",
            "https://github.com/dimanester/a\n",
            "https://github.com.evil.example/dimanester/x",
            "file:///C:/Windows",
            "ms-settings:privacy-location",
            "",
        ] {
            assert!(!url_allowed(bad), "{bad}");
        }
    }

    #[test]
    fn local_time_is_a_whole_zone_offset() {
        for unix in [1_768_435_200, 1_783_987_200] {
            let off = local_time(unix) - unix;
            assert!(off.abs() <= 14 * 3600, "{off}");
            assert_eq!(off % 900, 0, "{off}");
            assert_eq!(local_time(unix + 59) - (unix + 59), off);
        }
        #[cfg(not(windows))]
        assert_eq!(local_time(1_768_435_200), 1_768_435_200);
    }

    #[test]
    fn shell_thread_runs_jobs_in_order() {
        let (tx, rx) = std::sync::mpsc::channel();
        for i in 0..5 {
            let tx = tx.clone();
            assert!(on_shell_thread(move || {
                let _ = tx.send(i);
            }));
        }
        let got: Vec<i32> = (0..5)
            .map(|_| rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap())
            .collect();
        assert_eq!(got, vec![0, 1, 2, 3, 4]);
    }
}
