# airring-win

Windows primitives for AirRing: the Native Wi-Fi API (read-only), the
location consent check, shell and process helpers. See the crate docs
(`src/lib.rs`) and SPEC.md §1.2. This file records design notes and the
measurements taken on a real Windows host (SPEC.md §2).

## Modules

| module | what | notes |
|---|---|---|
| `wlan` | `Client` (`WlanOpenHandle` v2, closed on drop), interfaces, capability, `scan`, ACM notifications to an `mpsc::Sender<WlanEvent>`, `bss_list` → owned `RawBss`, `current_connection`, `rssi`, `channel`, `is_interface_gone`, `consent_state`, `open_location_settings` | read-only; see below |
| `shell` | `open_url` (http/https only), `open_settings_page` (`ms-settings:<page>` only), `copy_to_clipboard` | from LanRing, network targets removed |
| `console` | `on_ctrl_c` for the CLI | from LanRing |
| `process` | `is_elevated`, `ui_lang_ukrainian`, `disable_error_dialogs`, `client_area_animation`, `cpu_time` | from LanRing |

Every public item exists on every target. Off Windows, `Client::open`
returns `ErrorKind::Unsupported`, so no other WLAN call can be reached; the
pure parts (the `WLAN_BSS_LIST` layout parser, GUID text form, code
mappings) are tested on Linux.

### Design notes

* **Read-only.** The only WLAN calls are `WlanOpenHandle`,
  `WlanCloseHandle`, `WlanEnumInterfaces`, `WlanGetInterfaceCapability`,
  `WlanQueryInterface` (`current_connection`, `rssi`, `channel_number`),
  `WlanScan`, `WlanRegisterNotification`, `WlanGetNetworkBssList` and
  `WlanFreeMemory`. Nothing connects, disconnects, touches a profile or a
  setting; `WlanGetProfile` (which can return keys) is never called.
* **BSS list copy.** `WlanGetNetworkBssList(NULL SSID, dot11_BSS_type_any,
  FALSE)`. The allocation is read as a byte slice of `dwTotalSize` bytes
  (rejected if below 8 or above 64 MiB) and parsed by the portable
  `parse_bss_list`: fixed offsets of `WLAN_BSS_ENTRY` (360 bytes), checked
  against windows-sys with `offset_of!` at compile time. This also avoids
  reading the `BOOLEAN bInRegDomain` as a Rust `bool`. Entries that do not
  fit in the allocation are dropped; an IE range
  (`entry offset + ulIeOffset + ulIeSize`) outside it gives an empty `ie`
  and `ie_out_of_bounds = true`. SSID length is clamped to 32, the rate set
  to 126 values (`uRateSetLength` is in bytes). At most 4096 entries
  (`MAX_LIST_ENTRIES`) and 16 KiB of IEs per entry (`MAX_IE_BYTES`) are
  copied, so one read copies at most 64 MiB whatever the list says.
* **Notifications.** `Client::open_with_events(tx)` registers
  `WLAN_NOTIFICATION_SOURCE_ACM`. The callback runs on a WLAN service
  thread-pool thread, takes `Instant::now()`, maps the code (and the
  `scan_fail` reason DWORD) to an `EventKind` and sends; nothing else. The
  context (a boxed `Sender`) lives until drop, which unregisters
  (`WLAN_NOTIFICATION_SOURCE_NONE`), closes the handle (this waits for a
  callback in progress) and only then frees the box; if both calls fail
  the box is leaked rather than freed under a possible callback.
* **Errors** keep the Win32 code (`raw_os_error()`). `ERROR_ACCESS_DENIED`
  (5) has kind `PermissionDenied`; `consent_state` maps it to
  `Consent::Denied`. `current_connection` returns `Ok(None)` for
  `ERROR_INVALID_STATE` (not connected; measured) and
  `ERROR_NOT_SUPPORTED`; `rssi` and `channel` also for
  `ERROR_INVALID_PARAMETER` (optional opcodes some drivers reject). An
  unknown interface GUID is an error everywhere (`ERROR_NOT_FOUND`,
  measured for `capability`, `bss_list`, `current_connection` and `rssi`;
  std leaves its kind uncategorized, so test it with
  `wlan::is_interface_gone`), and a removed adapter is not mistaken for
  "not connected".
* **6 GHz hint.** The API reports PHY types, not bands. `SixGhzHint::No`
  (no HE/EHT PHY) is certain; `Possible` only says the adapter has HE or
  EHT. A 6 GHz BSS in the list settles it.
* **GUIDs** are `Guid([u8; 16])` in text byte order and print like netsh
  (`xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`).

## Security notes

What is `unsafe` here and why it is sound (M4 review). Everything else in
the workspace is safe Rust: `airring-core` and `airring-engine` are
`#![forbid(unsafe_code)]`; the app's few blocks (console attach, the
time zone, the shell thread's message loop, the fatal message box) are
plain FFI calls with local buffers. The radio data that crosses these
blocks is copied out first and parsed in safe code.

| where | what | why it is sound |
|---|---|---|
| `wlan::imp::open` / `close` | `WlanOpenHandle`, `WlanRegisterNotification` with a boxed `Sender` as context, `WlanCloseHandle` | the handle lives in `Client`, which is not `Clone`; `Drop` closes it exactly once and nothing uses it afterwards (drop needs ownership). The context box is freed only after unregistering (`WLAN_NOTIFICATION_SOURCE_NONE`) or closing succeeded, and both calls are documented to wait for a callback in progress; if both fail the box is leaked, never freed under a callback. A failed registration drops the half-built `Client`, which runs the same path. |
| `wlan::imp::callback` | the notification callback on WLAN service threads | null checks first; `L2_NOTIFICATION_DATA` and the 4-byte reason are copied with `read_unaligned`, and the reason only when `dwDataSize ≥ 4`. The context is used as `&Sender` (`Sender` is `Sync`; concurrent callbacks share it). The body maps a code and calls `send` (unbounded, never blocks; a closed receiver is ignored): no lock, no wait. It cannot panic, and runs inside `catch_unwind` all the same, so no unwind crosses the FFI boundary. |
| `wlan::imp::bss_list` | `WlanGetNetworkBssList`, the list read as `&[u8]` | the slice covers exactly `dwTotalSize` bytes of the service's allocation (rejected below 8 B or above 64 MiB) and lives shorter than the `WlanMem` guard that frees it. `u8` needs no alignment. All parsing is the portable `parse_bss_list`: `get`-based reads, entry and IE ranges checked with `checked_add` against the slice, counts capped (see above); it is fuzzed on Linux. |
| `wlan::imp::interfaces`, `capability`, `query`, `current_connection` | `WlanEnumInterfaces`, `WlanGetInterfaceCapability`, `WlanQueryInterface` | every returned buffer is owned by a `WlanMem` guard, so `WlanFreeMemory` runs on every path, early returns and errors included. Fields are read with `addr_of!` + `read_unaligned` (no references to possibly unaligned data). `WLAN_INTERFACE_INFO_LIST` has no size field: its `dwNumberOfItems` is trusted per the API contract and capped at 64. Query results are read only when the returned size covers the type (`WLAN_CONNECTION_ATTRIBUTES`, 4-byte values); all these structs are integers and arrays without invalid bit patterns. SSID lengths are clamped to 32. |
| `Client: Send + Sync` | the raw handle and context pointer | the WLAN API allows one handle from any thread; the context is touched only by the callback (shared `&Sender`) and by `Drop`. |
| `console` | `SetConsoleCtrlHandler` with a static `extern "system"` handler | the handler only touches statics (an `AtomicBool`, a `Mutex<Option<Box<dyn Fn>>>`); the CLI's callback only sets an `AtomicBool`. |
| `shell` | `ShellExecuteExW`, the clipboard (`GlobalAlloc`/`GlobalLock`/`SetClipboardData`) | the strings are NUL-terminated UTF-16 that outlive the call. `open_url` takes only `http(s)://` URLs and `open_settings_page` only `ms-settings:` plus `[A-Za-z0-9-]`, both without whitespace, quotes or controls; the app passes only constants (`Action::OpenUrl(&'static str)`, `ms-settings:privacy-location`), so no radio or user text reaches the shell. The clipboard memory is freed on every failure path and owned by the system after success. |
| `com`, `process`, `sys` | `CoInitializeEx`, token and language queries, `SetErrorMode`, `from_wide_ptr` | balanced init/uninit; out-pointers to locals; `from_wide_ptr` is `unsafe fn` with its contract documented. |

Read-only by construction: the only `Wlan*` calls are those listed in
the design notes. `WlanConnect`, `WlanDisconnect`, `WlanSetInterface`,
the profile functions and `WlanGetProfile` are not imported (the
crate's `windows-sys` items are named one by one). Nothing opens a
socket: `scripts/check-exe-imports.sh` fails a build whose exe imports
`ws2_32`, `wininet`, `winhttp`, `dnsapi`, `iphlpapi` and the like, and CI
runs it on `airring.exe` and `airring-cli.exe`.

Untrusted text: SSIDs reach the screen, the terminal and files only
through `airring_core::text::ssid_display` (control, bidi and invisible
characters escaped as `\xNN` / `\u{…}`, so neither a terminal escape
nor a look-alike padded with invisible characters gets through), WPS
names through `sanitize_name`; the CLI escapes every table cell and its
JSON once more, and the CSV export guards formulas.

## Tests

* Linux and Windows unit tests (`cargo test -p airring-win`): synthetic
  `WLAN_BSS_LIST` buffers (fields, SSID/rate clamping, IE ranges past the
  end and overflowing offsets, every truncation length, the entry and IE
  caps, 20k random mutations times `AIRRING_FUZZ_SCALE`), GUID parsing,
  code mappings, URL and Settings-URI validation.
* Windows host, `tests/w1_wlan.rs` (run with `AIRRING_WIN_FIXED=1`):
  always: interfaces vs `netsh wlan show interfaces` (GUID sets), PHY
  types, `bss_list` is `Ok` or `PermissionDenied` with bounded entries and
  no IE out of bounds, consent agrees with the gated call, the current
  connection agrees with the interface state, 20 register/unregister
  cycles free the context. With `AIRRING_WLAN_TESTS=1`: one `WlanScan`
  answered by `scan_complete`/`scan_fail` within 10 s; BSS count and
  channel set vs `netsh wlan show networks mode=bssid` (localized output
  is matched by "BSSID" lines and the first bare channel number after
  each). Skips print `SKIP <test>: <why>`.
* `examples/wlan_probe.rs`: the measurement tool below. It prints
  aggregates only (no SSID, BSSID or adapter name) and limits itself to
  one `WlanScan` per second and 60 s per run.

## Measurements

One PC: a Wi-Fi 5 adapter (2.4/5 GHz), Windows 11 24H2 or later, standard
user. The PC uses Ethernet, so the Wi-Fi interface was **not connected**
during every run. The airspace there is sparse: 4 BSSs (3 on 2.4 GHz, 1
on 5 GHz), so the percentages below are small-sample numbers. About two
minutes of requested scanning in total (at most one `WlanScan` per
second), plus 150 s of passive listening.

### Summary

| item | result | consequence for the design |
|---|---|---|
| location consent | `Granted` here; denied path tested only synthetically | consent screen and CLI exit 3 are tested on `SimBackend` |
| adapter | 1 interface, PHYs b/g/n/a/ac, no 802.11d | 6 GHz sector hidden until a 6 GHz BSS is seen |
| call cost | open ≈ 5 ms, `bss_list` 10–23 ms (first gated call ≈ 32 ms) | one read per scan is free |
| scan latency | `WlanScan` returns in ≈ 7 ms; `scan_complete` after 1.35–3.54 s | `wait_scan` timeout 5 s, then read the cache anyway |
| refused scans | none in 70 requests; requests during a scan are merged silently | no "refused" state; faster than ~2 s buys nothing |
| intervals | 1 s → completes every ≈ 2.1 s; 2 s → 2.0 s; 5 s → 5.0 s | default 5 s, minimum 2 s |
| notifications | `scan_list_refresh` in the same ms as `scan_complete` | treat both as one refresh trigger (dedupe) |
| background scans | Windows scans by itself every ≈ 61 s | without `WlanScan` the list is up to a minute old |
| list freshness | newest entry 0.8 s old at 1–2 s intervals, 3.8 s at 5 s | `host_timestamp` (FILETIME) is usable as "last heard" |
| IE blobs | 4/4 entries, 94–428 B, none out of bounds or truncated; 3 of 4 from probe responses | parse every entry; never expect a beacon layout |
| channel | DS 4/4 and HT 3/3 agree with `ulChCenterFrequency` | primary from `center_khz`, elements as cross-check |
| parser on real data | 4/4 parsed, all widths known, generation and security agree with netsh | see "Parser on real data" below |
| rate set | only 4–6 rates per entry | capabilities from IEs, never from the rate set |
| not connected | `current_connection` → `Ok(None)` (`ERROR_INVALID_STATE`) | the connected card is simply empty |

### Details

| item | result | consequence |
|---|---|---|
| consent | `Granted`: `bss_list` `Ok`, `current_connection` `Ok(None)`. The denied path is covered by the unit tests only (location was not switched off: that would change a setting). | Consent screen logic is tested on `SimBackend`. |
| interfaces | 1 interface, state `disconnected`; native 802.11, 802.11d not supported; PHY types 802.11b/g/n/a/ac; 6 GHz hint `No`. `netsh` lists the same GUID. | Hide the 6 GHz sector unless a 6 GHz BSS shows up. |
| API cost | `WlanOpenHandle` ≈ 5 ms; `WlanEnumInterfaces` < 0.1 ms; `bss_list` read + copy 10–23 ms (4 entries; the first gated call of a process ≈ 32 ms). | Negligible at one read per scan. |
| scan latency | `WlanScan` returns in ≈ 7 ms. `scan_complete` follows after 1.35–1.7 s in most scans and ≈ 3.54 s in some (the first scan after a pause, and now and then later); max seen 3.54 s. No `scan_fail` and no refused call in 70 requests (41 completes). | `wait_scan` timeout 5 s; on timeout read the cached list anyway. |
| `scan_list_refresh` | Arrives with every `scan_complete` (same millisecond), followed by `network_available` (the interface is disconnected and networks are visible). | Either event can trigger the read; dedupe them. |
| throttling, 1 s interval | 30 s: 30 requests, all accepted (no error), 13 `scan_complete`. 15 s: 15 requests, 6 completes, gap between completes 1.9–4.1 s (median 2.1 s). | Requests made while a scan runs are merged silently: no refusal, no extra notification. |
| throttling, 2 s interval | 30 s: 15 requests, all accepted, 12 completes; gap median 2.0 s (1.8–4.2 s); latency from the oldest unanswered request median 1.47 s. | |
| throttling, 5 s interval | 40 s: 8 requests, 8 completes; gap median 5.0 s (2.9–7.1 s); latency median 1.47 s. | Default interval 5 s, minimum 2 s (SPEC) fit: faster than ~2 s buys nothing. |
| list freshness | Age of the newest entry (`host_timestamp` vs system time) at the moment just before the next request: 1 s interval median 0.77 s; 2 s interval median 0.78 s; 5 s interval median 3.8 s (median entry 4.7 s). RSSI/timestamps changed between 58 of 64 consecutive reads; the BSSID set never changed (stable airspace). | The list read right after `scan_complete` is fresh; between scans it is the cache. `host_timestamp` is a usable FILETIME for "last seen". |
| IE blobs | Present for 4/4 entries, 94–428 bytes, none out of bounds, none truncated. | Parse every entry's IEs. |
| elements (entries containing) | HT 3/4, VHT 1/4, HE 0/4, EHT 0/4, RSN 4/4, WPA vendor 2/4, BSS Load 3/4, Country 2/4, WPS 3/4, RNR 0/4. IDs seen: 0 1 3 5 7 11 42 45 48 50 51 59 61 74 127 191 192 221. TIM (5) in 1/4 only: the other blobs come from probe responses. | Width from HT/VHT works here; HE/EHT and 6 GHz rely on synthetic tests. Parsers must not expect TIM or a beacon layout. |
| channel cross-check | DS Parameter channel vs channel of `ulChCenterFrequency`: 4 agree, 0 disagree. HT Operation primary channel: 3 agree, 0 disagree. SSID element vs `dot11Ssid`: 4/4 equal. netsh: same 4 BSSIDs on the same channels {1, 3, 149}. | `center_khz` is the primary channel's center: use it, DS/HT as cross-check. |
| other fields | `uRateSetLength` gives 4–6 rates per entry; beacon period 100 TU everywhere; all entries in the regulatory domain; `uLinkQuality − lRssi` 112–138. | The rate set is not a reliable capability source; use the IEs. |
| not connected | `current_connection` → `Ok(None)` (`ERROR_INVALID_STATE`), `rssi`/`channel` opcodes → `None`; scans, notifications and the BSS list work normally. | The connected card is empty; nothing else changes. |
| background scans | `wlan_probe listen 150` (no requests): Windows scans by itself every ≈ 61 s while disconnected (`scan_complete` at 11, 72, 133 s, each with `scan_list_refresh` and `network_available`, all delivered to our registration). Age of the newest entry between them 1.2–58 s (median 28 s). | Without our requests the list is up to a minute old: `WlanScan` is needed for live updates; background completes can be used as free refreshes. |

### Parser on real data (M1 gate)

`cargo run --target x86_64-pc-windows-gnu -p airring-engine --example
ie_live [-- --scan]` reads the BSS list, runs `Bss::from_observation` on
every entry and prints aggregates only. Result on the PC above (cached
list and after one scan, the same):

| item | result |
|---|---|
| entries | 4 read, 4 with IE, 4 parsed, 0 rejected |
| band / width | 2.4 GHz: 20 MHz ×2, 40 MHz ×1; 5 GHz: 80 MHz ×1; no unknown width |
| generation | Legacy 1, Wi-Fi 4 2, Wi-Fi 5 1 (all from the elements; netsh "radio type": 802.11g 1, n 2, ac 1) |
| security | WPA2-Personal 4, of which 2 WPA/WPA2 mixed; PMF none (netsh: WPA2-Personal / CCMP 4) |
| BSS Load / WPS text / country | 3 / 3 / 2 entries (netsh shows channel utilization for 3) |
| channel cross-check | DS 4 agree; HT primary 3 agree, 1 absent; 0 DS fallbacks; the first range always holds the center |
| SSID | OS name and SSID element equal in 4/4; none hidden |
| shape | 9–18 elements per entry; 0 truncated, 0 capped, 0 malformed RSN/WPA |
| time | `ie::parse` ≤ 10.5 µs, `from_observation` ≤ 31 µs on the first call, 2.5 µs mean over 1000 repeats |

No parser problem showed up. The element mix of these entries is pinned by
synthetic tests (`crates/core/tests/live_shapes.rs`), including WMM next to
the WPA element under the same Microsoft OUI.

Not measured here: the denied consent path on a real host, a connected
interface (signal/rates of the own network), 6 GHz, Wi-Fi 6/7 elements,
crowded airspace (hundreds of BSSs), adapter removal (only the
unknown-GUID error, `ERROR_NOT_FOUND`), `scan_fail` reasons.
