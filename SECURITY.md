# Security

This file describes what AirRing touches, what it trusts, and how to
report a problem. The README's "What AirRing does and does not do"
section is a shorter version of the first part. The design rules behind
it are in SPEC.md; the review of every `unsafe` block is in
[crates/win/README.md](crates/win/README.md) (Security notes).

## What AirRing does

AirRing (the window and `AirRing.exe --cli`) uses the Windows Native
Wi-Fi API only, and only these calls:

| call | what for |
|---|---|
| `WlanOpenHandle`, `WlanCloseHandle` | open and close the client handle |
| `WlanEnumInterfaces`, `WlanGetInterfaceCapability` | the Wi-Fi adapters and whether one may support 6 GHz |
| `WlanScan` | ask Windows for a scan, every 5 s by default (2 to 30 s; `--no-scan` never asks) |
| `WlanRegisterNotification` | learn when a scan has finished or an adapter comes or goes |
| `WlanGetNetworkBssList` | read the access points Windows heard |
| `WlanQueryInterface` | the current connection, its signal and channel |
| `WlanFreeMemory` | free what Windows returned |

A scan makes the adapter send the same probe requests Windows sends for
its own Wi-Fi list about once a minute. Nothing else goes out over the
air.

On Windows 11 24H2 and later these calls need the location permission
for desktop apps. AirRing only checks whether it is granted and, when you
click the button, opens the Settings page
(`ms-settings:privacy-location`); it never changes the setting.

## What AirRing never does

* **No network.** No sockets, HTTP or DNS: the exe imports none of
  `ws2_32`, `wsock32`, `mswsock`, `winhttp`, `wininet`, `urlmon`,
  `dnsapi` or `iphlpapi`, and CI and the release workflow fail a build
  that does ([scripts/check-exe-imports.sh](scripts/check-exe-imports.sh)).
  There is no update check, no telemetry, no crash upload and no online
  lookup: the MAC vendor table is built into the program. The only
  internet addresses in the program are the project page (About), the
  Support links and Microsoft's page about the location permission,
  opened in your browser when you click them.
* **No changes.** `WlanConnect`, `WlanDisconnect`, `WlanSetInterface`
  and the profile functions are not imported; `WlanGetProfile` (which can
  return Wi-Fi keys) is never called. AirRing never connects, disconnects,
  reads saved passwords, or changes a Windows, adapter or router setting.
* **No elevation.** It runs as a standard user and asks for nothing more.
* **No programs started.** The shell is used only for the constant links
  above and the location Settings page.

## Trust model

* **The radio is untrusted.** SSIDs and the 802.11 information elements
  come from any transmitter nearby. The Windows list and the elements are
  parsed by pure, bounded code (no indexing or `unwrap` on received
  bytes, element and list caps, linear time) and fuzzed in CI
  (`crates/core/tests/robustness.rs`, `crates/core/tests/hostile.rs`).
  The merged set holds at most 1024 access points, so a beacon flood
  cannot grow memory without bound. The release build aborts on a panic
  rather than continue in an unknown state.
* **Names are shown exactly, but safely.** Control, bidirectional and
  invisible characters in a network name are shown as visible escapes
  (`\x1B`, `\u{202E}`) in the window, the terminal output and the files,
  so a name cannot hide padding, reorder text or send terminal escape
  sequences. Look-alike letters of other scripts are not detected.
* **Exports are safe to open in a spreadsheet.** A CSV cell that could
  start a formula gets a leading `'`, at the start of the cell and after
  every `;` (Excel splits there in locales such as Ukrainian). The raw
  name is kept in hex (`ssid_hex`) whenever the shown form is not exact.
* **Local data stays local.** Settings, pins and labels live in
  `%APPDATA%\AirRing`; a crash leaves a short note in
  `%TEMP%\airring-crash.txt` without the panic message when that message
  could quote a network name. The local user and the PC are trusted.

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting on the repository
(Security → Report a vulnerability) rather than a public issue.
