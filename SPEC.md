# AirRing design specification

AirRing is a portable Wi-Fi analyzer for Windows 10/11 (x64). It shows the
access points the Wi-Fi adapter hears as a ring of channels, a table, a
signal history graph and a channel recommendation. It is a sibling of
RingScan and LanRing and reuses their stack and conventions.

Hard rules:

* **No network.** AirRing opens no sockets and makes no HTTP or DNS
  requests. The only radio activity it causes is `WlanScan`, i.e. the probe
  requests Windows sends on its own every minute anyway.
  `scripts/check-exe-imports.sh` rejects the networking DLLs.
* **Standard user.** No administrator rights, no driver, no monitor mode.
* **Untrusted radio input.** SSIDs and Information Elements come from any
  transmitter nearby. Parsers are bounded and never panic (`panic = abort`).
* **No real airspace data in the repository.** Tests, fixtures, demo data and
  screenshots are synthetic. Raw measurements go to the gitignored
  `measure/` directory; documents carry aggregates only.

## 1. Repository layout

```
crates/core    airring-core    platform-independent logic, forbid(unsafe)
crates/win     airring-win     Windows I/O (wlanapi, shell), stubs elsewhere
crates/engine  airring-engine  scan loop, backends, store, CLI, forbid(unsafe)
crates/app     airring         the GUI (eframe/egui 0.37, wgpu DX12)
scripts/       winrun.sh, check-exe-imports.sh, release-notes.sh
```

Stack: Rust 1.100 (pinned), cross-compiled from Linux/WSL to
`x86_64-pc-windows-gnu` with mingw-w64 and `+crt-static`. Dependencies are
kept minimal: `windows-sys 0.61.2`, `serde`/`serde_json`, `eframe`/`wgpu`.
A dependency is added in the same change as the code that uses it.

Much of [LanRing](https://github.com/dimanester/lanring) is reused, renamed and adapted:
`mac`, `oui` (with its generator and the IEEE table under `crates/core/data`),
`export` (CSV formula guard, JSON with `schema`), `text::sanitize_name`,
`format`, the `Rng` of `synth`; in `win` the `process`, `shell`, `sys`,
`console` and `test_util` modules; in `app` the theme, i18n, settings,
widgets, panels, virtualized table, harness and `--script` runner, console
attach, dialogs, support links and the ring geometry/tessellation code.
Reused code drops what AirRing does not need (no sockets, no WinHTTP).

### 1.1 core (`airring-core`)

* `chan`: band of a center frequency (2.4: 2400–2500 MHz, 5: 5150–5895 MHz,
  6: 5925–7125 MHz), channel number ↔ center frequency for each band
  (2.4: 1–14, 5: 32–177, 6: 1–233), the occupied range of a BSS from its
  primary channel, width and segment centers (20/40/80/160/320 MHz, 80+80
  as two ranges), overlap between ranges in MHz, DFS flags for 5 GHz
  channels 52–144, the 2.4 GHz 22 MHz DSSS / 20 MHz OFDM masks.
  *As built:* occupied ranges are clipped to the band edges (an illegal
  layout such as 2.4 GHz ch13 with the secondary above ends at 2500 MHz);
  a segment center that does not hold the primary is replaced by the
  standard block.
* `ie`: parser of the raw Information Element blob of a BSS entry. Returns
  an `IeSummary`: SSID bytes (if present), DS Parameter channel, HT
  Operation (secondary channel offset, STA channel width), VHT Operation
  (channel width, center segments 0/1), HE Operation incl. the 6 GHz
  Operation Information, EHT Operation (width incl. 320 MHz), RSN (group
  and pairwise ciphers, AKM suites → Open / WEP / WPA / WPA2-Personal /
  WPA2-Enterprise / WPA3-Personal (SAE) / WPA3-Enterprise / OWE, PMF
  required/capable), WPA vendor IE, Country (code and environment), BSS
  Load (station count, channel utilization /255), Extended Capabilities
  bits of interest, WPS device name and manufacturer (vendor IE, attributes
  bounded), the max number of spatial streams from HT/VHT/HE MCS sets, and
  the Wi-Fi generation (4/5/6/6E/7) from the elements present and the band.
  Rules: one `Reader` with explicit bounds; `#![deny(clippy::indexing_slicing,
  clippy::unwrap_used, clippy::expect_used)]` in the module; unknown or
  truncated elements are skipped, never fatal; total work is linear in the
  blob size; strings go through `text::sanitize_name`.
  *As built:* `ie/mod.rs` (parser, `IeSummary::{layout, security,
  generation}`), `ie/reader.rs` (the bounded `Reader`/`Elements`) and
  `ie/build.rs` (a `Builder` of synthetic blobs for tests and `synth`).
  "802.11b only" means no OFDM rate; any 6 GHz BSS is at least Wi-Fi 6E.
* `bss`: the `Bss` model (BSSID, SSID as raw bytes plus display form,
  hidden flag, band, primary channel, center frequency, occupied ranges,
  width with a `width_known` flag, RSSI dBm, link quality 0–100, security,
  generation, PHY type, beacon interval, capability bits, `IeSummary`
  extras, vendor from OUI or "locally administered", first/last seen,
  `connected` flag). Merge rules between scans: identity is the BSSID;
  fields are replaced by the newer observation; an entry missing from a
  scan is kept as stale and dropped after a configurable age (default 60
  s); a "physical AP" grouping links BSSIDs that differ only in the last
  nibble or in the locally administered bit of the same OUI base.
  *As built:* the channel comes from the center frequency, else from the
  DS Parameter channel, else the entry is rejected; the generation is the
  higher of what the elements and the PHY type say (drivers may pass
  partial elements); `hidden` is sticky and a name revealed by a probe
  response is kept while later observations of the BSSID are hidden;
  the layout fields are flat on `Bss` (width, `width_known`, seg0/seg1,
  ranges).
* `history`: per-BSSID ring buffer of (time, RSSI) samples, bounded by
  count and age (default 30 min at one sample per scan), with min/max/avg
  over a window. No persistence across runs.
* `advice`: channel recommendation per band. For each candidate the score
  is the sum over visible BSSs of `weight(rssi) × overlap fraction`, plus
  the BSS Load channel utilization of co-channel APs when present; weight
  rises steeply above −70 dBm and is small below −85 dBm. Candidates:
  2.4 GHz 1/6/11 (and the 1/5/9/13 plan as an alternative when channels
  12–13 are in use around), 5 GHz 20/40/80 MHz blocks with DFS marked.
  The own network is excluded from its own interference. Output is a
  ranked list with the reason ("2 strong APs overlap") for the GUI and the
  CLI. The text never claims more than the data shows.
  *As built:* the reason is a data enum (`Free`, `OnlyWeak`, `Strong`,
  `Busy`, `Overlap` with counts); GUI and CLI turn it into words. The
  overlap fraction is shared MHz over the narrower width. 5 GHz lists the
  20/40/80 MHz options of the six blocks in one ranked list
  (`best_of_width` filters); 6 GHz ranks the 14 80 MHz blocks. The
  1/5/9/13 plan is not offered for US/CA. `advise` counts every entry it
  is given (stale or not); the engine chooses what to pass.
* `mac`, `oui`, `export`, `text`, `format`: as in LanRing. Export columns:
  SSID, BSSID, vendor, band, channel, width, center MHz, RSSI, quality,
  security, generation, BSS load, first/last seen, connected.
  *As built:* 22 CSV columns (adds `ssid_hex`, `hidden`, `bssid_private`,
  `transition`, `pmf`, `stale`; BSS Load as stations plus utilization %);
  CSV times are ISO 8601 UTC, JSON times unix seconds via an
  `export::Clock` that maps the engine's monotonic ms to wall time.
  *M4:* `ssid_hex` is filled whenever the display form is not exact
  (`text::ssid_display_is_exact`), not only for invalid UTF-8. The
  display form escapes control, bidi and invisible characters and edge
  spaces visibly (`\xNN`, `\u{XXXX}`) instead of dropping them, so a
  padded look-alike never reads like the real name; look-alike letters
  of other scripts are not detected. `BssSet` holds at most 1024
  entries (stale ones go first, then the weakest; the connected one
  stays) and takes at most 4096 observations per merge.
* `synth`: deterministic demo airspace "apartment building": about 40 BSSs
  on 2.4/5/6 GHz with invented SSIDs, real public OUIs of large vendors plus
  random suffixes and a few locally administered BSSIDs, hidden SSIDs, one
  connected network, one open network and one WEP network, slow RSSI
  random walks and an AP that comes and goes. Same seed → same airspace.
  *As built:* `DemoAirspace::observations(t_ms)` is a pure function of
  seed and time (smoothed value noise for RSSI), 41 BSSs in 23 physical
  APs for the default seed.

### 1.2 win (`airring-win`)

Native Wi-Fi API (`Win32_NetworkManagement_WiFi`), standard user:

* `wlan::Client`: `WlanOpenHandle` (client version 2) / `WlanCloseHandle`.
* `interfaces()`: `WlanEnumInterfaces` → GUID, description, state.
* `scan(iface)`: `WlanScan` (no SSID, no IE data); completion via
  `WlanRegisterNotification` for `WLAN_NOTIFICATION_SOURCE_ACM`
  (`scan_complete`, `scan_fail`, and `scan_list_refresh` where available),
  delivered to a channel; the callback does no work beyond sending.
  *As built:* events are requested at open time,
  `Client::open_with_events(Sender<WlanEvent>)`; `WlanEvent { at, iface,
  kind }` carries the `Instant` taken in the callback and the interface
  GUID; `EventKind` also has `ScanListRefresh`, connection, interface
  arrival/removal and network (not) available kinds.
* `bss_list(iface)`: `WlanGetNetworkBssList` (any SSID, any BSS type) →
  owned `RawBss` per `WLAN_BSS_ENTRY`: SSID bytes (length clamped to 32),
  BSSID, BSS type, PHY type, `lRssi`, `uLinkQuality`, `bInRegDomain`,
  beacon period, timestamps, capability, `ulChCenterFrequency` (kHz),
  rate set, and a copy of the IE blob from `ulIeOffset`/`ulIeSize`, bounds
  checked against the list allocation. Memory freed with `WlanFreeMemory`.
* `current_connection(iface)`: `WlanQueryInterface` with
  `wlan_intf_opcode_current_connection` → SSID, BSSID, PHY, signal quality,
  RX/TX rate, auth/cipher; plus `wlan_intf_opcode_rssi` and
  `wlan_intf_opcode_channel_number` where supported.
  *As built:* `Ok(None)` when not connected (`ERROR_INVALID_STATE`,
  measured) or unsupported; an unknown or removed interface returns
  `ERROR_NOT_FOUND` everywhere (`wlan::is_interface_gone`).
* **Location consent.** Since Windows 11 24H2 the calls above return
  `ERROR_ACCESS_DENIED` unless location services are on and desktop apps
  may use location (learn.microsoft.com/windows/win32/nativewifi/
  wi-fi-access-location-changes). `consent_state()` reports `Granted`,
  `Denied` or `Unknown` from the result of a cheap gated call;
  `open_location_settings()` opens `ms-settings:privacy-location`.
  Nothing here changes system settings.
  *As built:* the gated call is `WlanGetNetworkBssList` (fetched and
  freed). The denied path is tested synthetically only: switching
  location off on the measurement PC would change a setting.
* `capability(iface)`: PHY types and a 6 GHz *hint* (the API exposes no
  band list: `No` is certain, `Possible` only means an HE/EHT PHY).
* `process`, `shell`, `sys`, `console`, `test_util`: from LanRing. `shell`
  keeps only `open_url` (http/https) and `open_settings_page` (validated
  `ms-settings:` pages) plus the clipboard; nothing launches programs.

Host tests run through `scripts/winrun.sh` with `AIRRING_WIN_FIXED=1` (one
stable exe path). They only read: interfaces, a scan, the BSS list, the
current connection. They print aggregates (counts per band and channel,
which IEs were present), never SSIDs or BSSIDs.

### 1.3 engine (`airring-engine`)

* `Backend` trait: `interfaces`, `request_scan`, `wait_scan(timeout)`,
  `bss_list`, `current_connection`, `consent`. Implementations:
  `WinBackend` (over `airring-win`) and `SimBackend` (over `synth`, virtual
  time, used by tests and `--demo`).
* `ScanLoop` on its own thread: request a scan every `interval` (default
  5 s, min 2 s), wait for the notification or a timeout (Windows throttles
  scans; a scan that is refused or times out still reads the cached list),
  read the list, parse IEs, merge into the store, update history and
  advice, and send `Event::{Started, Snapshot, Note, ConsentDenied,
  AdapterGone, Stopped}`. Commands: pause, resume, scan now, change
  interface, change interval, stop.
  *Measured (crates/win/README.md):* `scan_complete` follows `WlanScan`
  after 1.35–3.54 s, so `wait_scan` times out after 5 s;
  `scan_list_refresh` arrives in the same millisecond and is one trigger
  with it; a request made during a running scan is merged silently (no
  error, no extra notification), so faster than ~2 s buys nothing;
  Windows also scans by itself about every 61 s, and those completes can
  serve as free refreshes. `AdapterGone` comes from
  `EventKind::InterfaceRemoval`, `is_interface_gone` or an empty
  interface list. The primary channel is taken from `center_khz`; the
  DS/HT elements agreed with it on every real entry.
* `Store`: the merged BSS set, history, physical AP groups, advice.
* CLI (`airring.exe --cli`, also `airring-cli.exe`):

  ```
  airring --cli [--json|--csv] [--interface NAME|GUID] [--band 2.4|5|6]
                [--watch SECONDS] [--interval SECONDS] [--advice]
                [--list-interfaces] [--no-scan]
  ```

  Default output: an aligned table sorted by band, channel, signal.
  `--watch` repeats and appends (JSON lines with `--json`). Exit codes:
  0 OK, 1 cannot start (no Wi-Fi adapter, service stopped), 2 usage error,
  3 location consent denied (with the settings hint on stderr), 130 Ctrl+C.

*M2:* the loop is `monitor::start(Box<dyn Backend>, MonitorConfig)` →
(`MonitorHandle`, `Receiver<Event>`) on one thread; there is no separate
`Store` type: the loop keeps the core `BssSet` and computes the advice,
while each consumer feeds its own `History` from the snapshots (the
snapshot carries the merged set, the stale flags and the advice). The
backend method is `connection` (not `current_connection`); `now_ms` and
`sleep_until(until, &Wake)` let the simulator run on a virtual clock so
the loop tests are exact. Events add `NoAdapter` (no interface or the
WLAN service stopped, retried every 10 s) and `Paused(bool)`;
`ScanWait::NotRequested` covers `--no-scan` and a refused request. The
advice is computed over the entries of the latest list only (stale ones
may be gone), with the own network excluded. The CLI is
`airring-cli.exe` (console subsystem) and `airring.exe --cli`; it adds
`--all` (stale entries, every advice option), `--count N` with
`--watch`, `--interface #` (by number), `--demo`, `--version`; exit code 1
also covers an unknown interface and no result within 30 s, and
`--list-interfaces` with a scan option is a usage error. Details:
`crates/engine/README.md`.

### 1.4 app (`airring`)

Layout (as LanRing): toolbar (interface, Pause/Scan now, interval, band
filter, search, color mode, Export, settings); left card (interface and
driver, connected network with signal, channel, width, rates, security;
band counts; legend; ♥ Support); center ring; right table; bottom history
graph (collapsible); status bar (last scan time, AP counts, notes).

**Channel ring.**

* Angle is frequency. The circle is split into band sectors: 2.4 GHz,
  5 GHz (with the DFS range tinted and unused gaps compressed), 6 GHz
  (shown when the adapter supports it or a 6 GHz BSS is seen; otherwise
  2.4 and 5 share the circle). A thin inner scale shows channel numbers.
* Every BSS is a hill: an arc over its occupied range with sloped flanks
  (spectral mask), outer radius from RSSI (−95 dBm near the center, −30 dBm
  at the edge), translucent fill and a solid outline. Overlap is visible as
  stacked translucency.
* Color modes: by SSID (stable palette, same SSID on several BSSIDs shares a
  color), by security (open/WEP red, WPA2 amber, WPA3 green), by
  generation.
* The connected network is drawn on top with a thick outline; the table
  selection is highlighted and others dimmed. Hover shows a tooltip with
  every field; click selects in the table; right click: copy SSID / BSSID /
  row, pin to history, set a label, hide.
* Center disc: connected SSID, RSSI, channel/width, link rate, and the top
  advice for its band ("Better: channel 44").
* RSSI changes animate between scans (0.25 s ease); no repaint when idle
  apart from that animation and the scan pulse.

**Table.** Virtualized, sortable: pinned/connected marker, SSID (hidden as
"‹hidden›"), BSSID, vendor, band, channel, width ("?" when unknown), signal
(dBm with a bar), security, Wi-Fi generation, BSS load, last seen. Filter by
band, search over all fields, group by SSID, show stale entries dimmed.
Keys: ↑↓, Enter, Ctrl+C, F5 (scan now), Space (pause), Ctrl+F, Esc.

**History graph.** Custom painter (no plot crate): dBm over time for the
connected network and pinned BSSs (up to 8), the selected one bold; a big
current-dBm readout for walking around with a laptop; window 1/5/15/30 min.

**Advice panel.** Per band: ranked channels with the score bar and reason;
the own channel marked.

**Consent screen.** When the backend reports `ConsentDenied`: what is
needed, why Windows asks, a button that opens location settings, and a
retry.

Settings (`%APPDATA%\AirRing\data\app.ron`, versioned and sanitized as in
LanRing): language, theme, scan interval, color mode, history window,
stale age, show 6 GHz sector, pinned BSSIDs and labels. `--demo` uses the
simulator; `--script` drives the GUI for screenshots and assertions.

*M2:* the ring, the history graph and the advice view are placeholders
behind the contracts M3 keeps (`ring::show`, `history_view::show`,
`advice_view::show`; `crates/app/README.md`): annular sectors per occupied
range instead of hills with flanks, 5 GHz gaps not yet compressed, no scan
pulse. The advice is a toggleable card in the left panel under the
connected-network card rather than a separate panel. Beyond the spec: a
Load column (hidden by default) and columns that step aside on a narrow
table ("no room" in the header menu); status screens also for "no Wi-Fi
adapter" and "the adapter is gone"; settings add start paused, show stale
entries, the 6 GHz sector as Automatic / Always / Never, group by network
name, the visible columns, the sort and the panel toggles; the interval
choices are 2 / 5 / 10 / 30 s. `--demo=consent-denied|no-adapter|gone`
starts the simulator in those states. Scripts need `--demo`; `--live
--script-file` (development only) drives the window on the real adapter
and its harness log leaves out BSSIDs, names, copied text and the window
title. Screenshots stay in the git-ignored `shots/` until the M3/M4 set
goes to `docs/screenshots`.

*M3:* the ring, the history graph and the advice card are built behind
the same contracts (`crates/app/README.md` has the modules and probes).

* **Ring layout.** Angles run clockwise from 12 o'clock, with a gap
  there for the level scale. Band shares are not by MHz: 6 GHz takes
  12 % of the circle with one access point (or none, set to Always),
  more with every further one, up to 40 % (M4; M3 had a fixed 26 %);
  2.4 and 5 GHz share the rest 35 / 65 % (a band chip gives one band
  the whole circle). Inside a band
  the sub-bands (5 GHz U-NII-1/2/2e/3, 6 GHz U-NII-5 to 8) share the
  room by activity: an empty one shrinks to a minimum slice (room for
  its first channel number), the rarely used ranges (5 GHz 32 and
  68–96, 2.4 GHz 14) take no room unless used, and a change eases over
  0.3 s. The 6 GHz sector shows when the adapter may do 6 GHz or a
  6 GHz BSS is heard (setting Automatic / Always / Never). Level:
  −95 dBm at the inner track, −30 dBm at the edge, `x^0.75` so weak
  hills stay visible; hills are polar trapezoids with `w/8` flanks,
  clipped at span joins and band edges (M4).
  Below an outer radius of 130 pt the level scale, the channel numbers
  and the names are left out; names never overlap (polar boxes), and
  the center disc fits its lines to the chord or uses shorter wording.
* **Advice.** Candidates are ranked at the own network's width (else
  80 MHz; 20 MHz in 2.4 GHz). A caveat (DFS, the 1/5/9/13 plan) ranks a
  candidate first only when it is about half as busy; channels 12–13
  are never first and 14 never offered; 6 GHz is offered only when a
  6 GHz BSS is heard, and above channel 93 only where the area shows the
  whole band is open. The verdict says "better" only when the own
  channel is at least 1.5× and 0.25 worse than the best candidate at the
  own width, and keeps it while 1.25× and 0.15 (hysteresis in the view,
  per connected BSSID). The score bars are relative to the band's
  busiest option, and red only when an option is both 3× the band's
  quietest and busy (M4; M3 had a fixed scale); when even the quietest
  option is busy a calm note names the least crowded one. The card says
  it is an estimate from what this PC hears.
* **History.** The right edge is the latest snapshot, not the clock;
  the time axis slides to it over 0.45 s. The connected line, up to 8
  pins and the selection, in the ring's colors; gaps longer than three
  intervals + 2 s break a line; the focused line is bold with a fill;
  a hover crosshair with non-overlapping value bubbles; legend chips
  select, pin and unpin; the walk mode shows a big readout, its quality
  word and min / average / max.
* **Repaints.** Nothing asks for frames at rest: the ring only while a
  hill eases (0.25 s), the layout moves (0.3 s) or the scan pulse runs
  (0.6 s), the graph only while its axis slides; the status bar's
  seconds tick is the only timer. Headless tests assert a resting ring
  and graph request no repaint; the harness `idle` measures it (paused:
  about one frame in 5 s).
* Demo states added: `--demo=crowded` (the access points four times over)
  and `--demo=no-6ghz` (no 6 GHz adapter or BSS). The default table is
  600 pt so the ring keeps its scales at 1360 × 840.

*M4:* review and release polish, details in the crate READMEs.

* **App.** The smallest window (820 × 560) keeps the ring at an outer
  radius of 150 pt: the left panel, the table and the history yield
  first and get their sizes back with the room. The history's quality
  words sit in a gutter beside the plot; the walk readout's number
  shrinks so min / average / max stay in view. The app drains the scan
  loop's events in `App::logic` too (eframe runs it while the window is
  minimized) through a bounded queue that drops snapshots when full. A
  crash note keeps only constant panic messages (a formatted one may
  quote a network name). Edited settings files with huge lists load in
  linear time.
* **Engine and CLI.** A closed output pipe ends the CLI (exit 0 on
  `BrokenPipe`, 1 on other write errors), every table cell and JSON
  string is escaped for the terminal, bad arguments are never echoed
  raw.
* **Win.** The BSS list copy is capped (4096 entries, 16 KiB of
  elements each), the notification callback runs inside
  `catch_unwind`, and every `unsafe` block has its reasoning in
  `crates/win/README.md` (Security notes).
* **Release.** README with the location permission, what AirRing does
  and does not do, FAQ and known limitations; `docs/screenshots` from
  `--demo` only; CHANGELOG 0.1.0. The release ships `AirRing.exe` only
  (the CLI is `AirRing.exe --cli`); CI builds and import-checks
  `airring-cli.exe` too. Microsoft Defender found nothing in a local
  scan of both 0.1.0 release exes (`crates/app/README.md`, Defender
  scan), and the redacted live check of the release build passed (same
  file, Live check (M4 gate)).

## 2. Tests and measurements

* Linux CI: `chan` tables (all channels of each band, widths, overlap),
  `ie` golden synthetic elements per type plus fuzz-lite (200k mutations,
  no panic, linear time), `bss` merge and grouping, `history` bounds,
  `advice` scenarios, export (CSV formula guard), engine on `SimBackend`
  (intervals, pause, consent denied, adapter gone), CLI output and exit
  codes, app logic (ring hit-test, angle↔frequency mapping, sort/filter).
* Windows host (`winrun.sh`, `AIRRING_WIN_FIXED=1`): interfaces vs `netsh
  wlan show interfaces`, BSS count and channels vs `netsh wlan show networks
  mode=bssid` (aggregates only), scan notification latency, how often
  `WlanScan` is honored (throttling), which IEs the driver passes.
* GUI: scripted `--demo` runs in EN/UK, light/dark; only these screenshots
  go to `docs/screenshots`.
* Measured on one PC (a Wi-Fi 5 adapter, 2.4/5 GHz, Windows 11 24H2 or
  later, interface not connected, 4 BSSs nearby). 6 GHz, Wi-Fi 6/7, a
  connected interface and denied consent are covered by synthetic tests
  only; the README says so. Results and their design consequences:
  `crates/win/README.md`.
* Real-data parser check: the dev example `airring-engine/examples/
  ie_live.rs` runs `Bss::from_observation` over the live list and prints
  aggregates only; the element shapes it met are pinned by
  `crates/core/tests/live_shapes.rs` (synthetic values).

## 3. Milestones

| | Work | Done when |
|---|---|---|
| M0 | Skeleton from LanRing, logo, spec, private repo, CI | fmt/clippy/tests green, exe builds, import check passes |
| M1 | win wlan + host measurements; core chan/ie/bss + fuzz; core history/advice/synth/export | Linux and host tests green; findings in `crates/win/README.md` |
| M2 | engine + CLI; GUI shell (panels, table, theme, i18n) | CLI agrees with netsh in aggregate; demo screenshots |
| M3 | channel ring, history graph, advice panel, live integration | demo screenshots EN/UK light/dark; live run locally |
| M4 | security and parser review, Defender scan, README/FAQ, CHANGELOG 0.1.0, history audit | findings closed, CI green; publishing on a separate "yes" |

## 4. Risks

* Location consent off → nothing visible: consent screen, CLI code 3.
* Scan throttling: Windows does not refuse requests but merges those made
  during a running scan; completes come at most every ~2 s and 1.4–3.5 s
  after a request. The UI says when the list is from the cache.
* Drivers that pass partial IEs: width from HT/VHT if HE/EHT missing,
  otherwise 20 MHz with `width_known = false` ("?").
* SSIDs with control, bidi or invisible characters, invalid UTF-8 or
  zero bytes: escaped visibly for display (`\xNN`, `\u{XXXX}`), raw
  bytes kept for export (hex whenever the display form is not exact).
* Antivirus: no sockets and no packing make PUA flags unlikely; SLSA
  provenance as in LanRing.
