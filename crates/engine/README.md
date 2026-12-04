# airring-engine

The scan loop of AirRing (SPEC.md §1.3): it asks the adapter for a scan
every few seconds, reads the BSS list, merges it into the model, computes
the channel advice and streams events to the GUI or the CLI. It reaches the
adapter only through the `Backend` trait, with two implementations: the
simulator (`sim`, over the demo airspace of `airring-core`) and the Windows
backend (`winnet`, over `airring-win`). The CLI (`cli`, binary
`airring-cli`, also `airring.exe --cli`) runs on either. The crate is
`#![forbid(unsafe_code)]`; everything is tested on Linux over the
simulator.

| module | content |
|---|---|
| `backend` | `Backend` (`interfaces`, `request_scan`, `wait_scan`, `bss_list`, `connection`, `now_ms`, `consent`, `sleep_until`), `IfaceInfo`, `ConnInfo`, `ConsentState`, `ScanWait`, `Wake` |
| `monitor` | `start` → (`MonitorHandle`, `Receiver<Event>`), `MonitorConfig`, `Event`, `Snapshot`, `Note`, `clamp_interval`, `ids_equal`, the timing constants |
| `sim` | `SimBackend` (`demo`, `demo_realtime`, `new` + `SimOptions`, `with_*` builders, `clock`, `control`, `advance`), `SimClock` (`advance`, `settle`), `SimControl`, `SimScan`, `DEMO_IFACE(_2)` |
| `winnet` | `WinBackend::new`, `observation` (raw entry → model input, shared with `examples/ie_live.rs`), `conn_info`, `filetime_now` |
| `cli` | `run_cli`, `run_cli_with` + `CliIo` (any backend, explicit streams, injectable wall clock), `parse_args` → `Command` / `ScanArgs` / `Format`, `reason_text`, `note_text`, `security_text`, exit-code constants |

## The scan loop

`start(Box<dyn Backend>, MonitorConfig)` spawns one thread (`airring-scan`)
and returns a handle and a receiver. One **round** runs every `interval`
(default 5 s, clamped to 2–60 s), at start and on `scan_now`:

1. Enumerate the interfaces (< 0.1 ms on the measured PC). The configured
   interface is used if present, else the connected one, else the first. A
   changed set re-sends `Started`; the active interface missing is
   `AdapterGone`.
2. While location consent is denied, only re-check it (`Backend::consent`,
   one gated read) and go on as soon as it is granted.
3. `request_scan`, then wait up to `wait_timeout` (5 s) for the end of
   that scan. The wait is `wait_scan(ZERO)` polls between
   `sleep_until(deadline, wake)` calls: it wakes at once on a command or
   when the backend has the result, and costs nothing while idle.
4. Read the list even when the scan failed or timed out (Windows keeps the
   cached list; `from_cache = true`), read the connection, mark the
   connected BSS by BSSID, merge into a `BssSet` (`stale_ms`, default
   60 s), compute `advice::advise` over the **fresh** entries (those of
   this round's list: what the GUI shows by default; stale ones would
   count networks that may be gone) with the own network excluded, and
   send a `Snapshot`.

The next round is due one interval after the previous one *started*; a
round that took longer (a 5 s wait at a 2 s interval) is followed at once.
Windows merges requests made while a scan runs, so this never piles up.

### Events

| event | when |
|---|---|
| `Started { interfaces, active }` | at start, after an interface switch, when the interface set changes, after a fallback |
| `Snapshot(Arc<Snapshot>)` | after each round with a list: `seq`, `at_ms`, `iface`, `bss` (merged, stale included, ascending BSSID), `stale`, `connection`, `connected_bssid`, `advice`, `scan`, `from_cache` |
| `Note(ScanFailed(code))`, `Note(ScanTimedOut)` | before the snapshot of a round whose scan failed / timed out |
| `Note(ListReadFailed(text))` | the list read failed (no snapshot that round) |
| `Note(InterfaceChanged)` | the loop moved to another interface by itself |
| `ConsentDenied` | consent found denied; again after each explicit `scan_now` retry; the next `Snapshot` means granted |
| `NoAdapter` | no interface (or the WLAN service stopped); retried every 10 s; again after each explicit retry |
| `AdapterGone` | the active interface went away; the BSS set is cleared and the loop continues on another interface or reports `NoAdapter` |
| `Paused(bool)` | after `pause` / `resume` (only on a change) |
| `Stopped` | the loop ended |

`ScanWait` in a snapshot: `Completed`, `Failed(reason)`, `TimedOut`,
`NotRequested` (`MonitorConfig::scan == false`, or the request itself
failed). The signal history is not in the snapshot: consumers feed their
own `core::history::History` from the snapshots.

### Commands

`pause` (abandons a round in progress), `resume` (a round at once),
`scan_now` (a round at once, also while paused; the schedule restarts from
it), `set_interval` (clamped; due one new interval after the last start),
`set_interface(id)` (fresh set; an unknown id keeps the active interface),
`stop`. Commands go through a channel and ring the loop's `Wake`; the loop
serves them within milliseconds even in the middle of a scan wait (test
`commands_are_served_promptly_in_real_time`: < 250 ms bound, typically
well under 1 ms). Dropping the handle stops the loop and joins it for at
most 2 s (a backend call in progress is not interrupted; past the bound the
thread finishes on its own).

### Resources

One thread; the BSS set holds what the adapter heard within `stale_ms`,
at most 1024 entries (`core::bss::DEFAULT_MAX_ENTRIES`; one merge parses
at most 4096 observations, the connected one always): under a beacon
flood or a crowd of randomized hotspot addresses the stale entries go
first, then the weakest fresh ones, never the connected one, so every
snapshot (a copy of the set) stays bounded as well. The Windows list
read itself is capped at 4096 entries and 16 KiB of IEs each
(`airring-win`). The event channel holds 64 events. A snapshot that finds it full is
dropped (the next one carries the whole state anyway); the rare state
events wait for room, polling every 10 ms, and give up as soon as `stop`
is called (a shared flag, seen without a trip through the command queue),
so a consumer that stopped reading cannot pin the thread or the adapter.
`Stopped` itself is sent only if there is room (otherwise the consumer
sees the channel close, which means the same). A dropped receiver ends the
loop. Consumers that forward events into an unbounded queue of their own
take over the job of bounding it.

The loop trusts the backend clock only as far as it must: if it jumps
backwards, the next round is rescheduled one interval (or one no-adapter
retry) from the new time and the scan wait keeps its 5 s bound, instead of
sleeping until the old time comes back.

## Backends

**Error conventions** (the loop relies on them): `PermissionDenied` =
location consent denied, `NotFound` = the interface is gone, anything else
= that one call failed.

**`WinBackend`** opens the WLAN client lazily with notifications and
reopens it after a failure. A forwarding thread moves notifications into
a bounded queue (256) and rings the loop's wake; it ends when the client
is dropped. `wait_scan` takes the first `scan_complete`,
`scan_list_refresh` or `scan_fail` of the interface that is not older than
the latest request, so the measured pair (both in the same millisecond)
is one result and its second half is discarded at the next request;
`interface_removal` not older than the request gives `InterfaceGone` (an
older one is an adapter that came back with the same GUID; a removal
before the request makes the request fail). The first `sleep_until`
installs the loop's wake and returns at once if a notification was
already queued (it could not ring yet). `ERROR_NOT_FOUND`
(`wlan::is_interface_gone`) becomes `NotFound`. `observation()` maps a
raw entry; `seen_ms` comes from the entry's `host_timestamp` (FILETIME,
clamped to the last 10 min), so the cached list keeps its true age; the
backend clock starts at 10 min for that reason. Driver values are kept
sane: link quality clamped to 0–100, RSSI clamped to −127..=0 dBm
(`RSSI_RANGE_DBM`; the connection's optional RSSI is dropped outside it),
the PHY type keeps its raw bits (IHV values included; the model calls
them unknown). The SSID is the OS's; the model reads the SSID element
only when it is empty. The 6 GHz hint comes from
the interface capability (cached). The only calls are the read-only ones
of `airring-win` plus `WlanScan`.

**`SimBackend`** runs the demo airspace (41 BSSs, one connected): scans
end 1.5 s after the request (requests during a scan merge), the list is
the airspace at the end of the latest scan or of Windows' background scan
every 61 s. Options: consent denied, no adapter, the adapter gone at a
time, a second (disconnected) interface, scans that fail or never end; all
switchable at run time through `SimControl`, which also counts scan
requests and list reads. Clocks: `demo_realtime` (wall clock, `--demo`),
`demo` (virtual: `SimClock::advance(ms)` steps from one wake-up of the
sleeping loop to the next and returns when the loop sleeps again, so the
tests are exact and take milliseconds), `with_auto_advance` (virtual,
free-running: the clock jumps to whatever the loop sleeps until; CLI
tests). A finished scan that nobody collects (the loop was paused during
it) wakes `sleep_until` once, as Windows' notification ring does; after
that the sleep ignores it (before M3's gate a paused demo spun a core
there).

## CLI

```
airring-cli [--json|--csv] [--advice] [--all] [--interface NAME|ID|#]
            [--band 2.4|5|6] [--no-scan] [--watch SECONDS [--count N]]
            [--interval SECONDS] [--demo]
airring-cli --list-interfaces [--json] [--demo]
airring.exe --cli ...
```

* Default: one round, then an aligned table sorted by band, channel and
  signal: marker (`*` connected, `~` stale), dBm, SSID (`‹hidden›`),
  BSSID, vendor (the physical AP's for a virtual BSSID, `private` for a
  locally administered one), band, channel/width (`?` when unknown),
  security (`WPA2/WPA3-Personal` for transition modes), generation. A
  header line names the interface, the time (UTC) and the counts per band.
  Columns are padded by terminal width: East Asian wide characters and
  emoji count two columns, combining marks none (a small built-in table).
  Right-to-left SSIDs are printed in logical order; a terminal that
  applies the bidi algorithm may still show such a cell reordered, but
  it stays in its column.
* Output safety: SSIDs come escaped from `text::ssid_display` (control,
  bidi and invisible characters as `\x1B` / `\u{202E}`), WPS names
  sanitized; on top of that every table cell, the header and the notes
  go through `cli::terminal_safe` and every JSON text through
  `cli::json_terminal_safe` (DEL, C1, bidi and zero-width characters as
  `\uXXXX`; serde escapes the C0 controls), so no terminal escape
  sequence reaches the terminal raw, whatever its source (the OS's
  adapter description included). Values echoed in usage errors are
  escaped the same way. The CSV guards formula cells (core `export`).
* A closed report stream (`airring-cli --watch 5 | head`) ends the run
  at the next write with exit code 0; another write error ends it with
  1 and a message. There is no `print!` (it panics on a closed pipe).
* `--json`: core `export::to_json` (schema 1) with `notes`
  (`ScanTimedOut`, `ScanFailed:0x…`, `NoScan`, `FromCache`); pretty for
  one round, one compact object per line with `--watch`. `--csv`: core
  `export::to_csv`; with `--watch` the header once, then rows.
* `--advice`: the best channels per band (top 5, and the current one if
  further down; every option with `--all`) with score, flags (current,
  DFS, 1/5/9/13 plan) and the reason in English; `--json` gives the same
  as an object with `advice`.
* `--watch S`: a report every S seconds (2–86400) until Ctrl+C or
  `--count N`; the scan interval is S up to 60 s unless `--interval` says
  otherwise. Only fresh entries are printed unless `--all`.
* `--no-scan` reads the list Windows holds (no `WlanScan`).
* `--list-interfaces` takes only `--json` and `--demo`; any scan option
  with it is a usage error.
* Exit codes: 0 done, 1 could not run (no adapter, service stopped,
  interface not found, no result within 30 s), 2 usage, 3 consent denied
  (with the Settings hint on stderr), 130 Ctrl+C (what was printed stays).
  Notes go to stderr.

`airring-cli.exe` is a console-subsystem binary; `airring.exe --cli`
attaches to the parent console (in the app crate) and calls `run_cli`.

## Tests

* `cargo test -p airring-engine` (Linux, no adapter): unit tests of every
  module; `tests/monitor.rs` (schedule and interval changes, pause /
  resume / scan now, a pause abandoning a running scan, stale aging and
  dropping, consent denied → granted, no adapter and its 10 s retry,
  adapter gone with and without a fallback, timed-out and failed scans
  reading the cache, `--no-scan` mode, interface switching, command
  latency in real time, drop of the handle or the receiver, a slow
  consumer); `tests/cli.rs` (golden table / CSV / JSON / advice of the
  demo in `tests/golden/`, regenerate with `AIRRING_BLESS=1`; sorting,
  band filter, `--watch` JSON lines / CSV / table, `--no-scan`, timeouts,
  interfaces by number / description / id, every exit code, usage errors,
  Ctrl+C); `tests/odd.rs` (a scripted backend that misbehaves: interface
  sets that change order, vanish, fail and come back, empty and 5000-entry
  junk lists with extreme RSSI, PHY and timestamp values, a connected
  BSSID missing from the list, a clock that jumps back an hour; a consumer
  that stops reading while every round sends a note, and `drop` of the
  handle still ending the thread within 0.5 s; the CLI in every format
  over that junk; table alignment with CJK, Arabic, hidden and invalid
  UTF-8 SSIDs); `tests/hostile.rs` (terminal escapes, bidi and invisible
  characters in SSIDs, WPS names and the adapter description through
  every format and `--list-interfaces`, nothing raw reaches the output;
  a report stream that closes after a few bytes ends `--watch` and the
  one-shot formats with 0 and no further writes, another write error
  with 1; huge, negative, unknown and out-of-range arguments are usage
  errors that do not echo raw text).
* Windows host, read-only, `AIRRING_WIN_FIXED=1`, output reduced to
  aggregates before looking at it:
  `cargo run --release --target x86_64-pc-windows-gnu -p airring-engine
  --bin airring-cli -- --list-interfaces --json`, `--json --no-scan` and
  `--json` (one scan). On the measurement PC (see `crates/win/README.md`):
  one interface, consent granted, 7 BSSIDs on 2.4/5 GHz; the count and the
  channel set agree with `netsh wlan show networks mode=bssid`; the
  cached list's entries were 43–103 s old, those after one scan 0–1 s.
  Review re-run: `--watch 2 --count 3 --json` gave 3 JSON lines in about
  7 s (exit 0), the table's BSSID column is aligned on every row,
  `--advice --band 5` exits 0, `--band 7` and `--list-interfaces
  --no-scan` exit 2, `--interface 9` exits 1; the per-channel counts agree
  with `netsh` exactly. M2 gate re-run: `--list-interfaces --json` (one
  interface, consent granted, not connected), `--json` (7 BSSIDs, 5 on
  2.4 GHz and 2 on 5 GHz, ages 1–8 s, no notes; count and per-channel
  set identical to `netsh`) and `--advice --json` (5 candidates per
  band), all exit 0.
* `scripts/check-exe-imports.sh` passes for the release
  `airring-cli.exe` (kernel32, ntdll, msvcrt, bcryptprimitives, the synch
  API set, wlanapi).
