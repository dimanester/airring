# AirRing

[![CI](https://github.com/dimanester/airring/actions/workflows/ci.yml/badge.svg)](https://github.com/dimanester/airring/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/dimanester/airring)](https://github.com/dimanester/airring/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/dimanester/airring/total)](https://github.com/dimanester/airring/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

AirRing is a free, open-source Wi-Fi analyzer for Windows that draws the
airspace around you as a ring. The 2.4, 5 and 6 GHz bands go around a
circle, and every access point your Wi-Fi adapter hears is a hill over
the channels it occupies: as wide as its channel, as tall as its signal
is strong. Crowded channels, overlapping networks and empty stretches
show at a glance, which a list or a flat chart of 60 channels does
poorly. Next to the ring are a table of the access points, a signal
history graph with a walk mode, and an estimate of which channel would
be quieter for your own router. AirRing needs no administrator rights,
no installer and no network connection: it only reads the list of
access points that Windows already keeps. Its interface is in English
and Ukrainian.

It is a sibling of [RingScan](https://github.com/dimanester/ringscan)
(disk usage) and [LanRing](https://github.com/dimanester/lanring) (LAN
scanner).

![AirRing showing a simulated apartment building: the channel ring with the 2.4, 5 and 6 GHz sectors and one hill per access point, the connected network in the center, the adapter, network and channel advice cards on the left, the access point table on the right and the signal history at the bottom](docs/screenshots/main-light.png)

*The screenshots show AirRing's built-in demo airspace, not real networks.*

## Download

Get **`AirRing.exe`** from the
[latest release](https://github.com/dimanester/airring/releases/latest).
It runs on Windows 10 and 11 (x64). There is nothing to install: put the
exe anywhere and start it. Settings, pins and labels are kept in
`%APPDATA%\AirRing`.

The exe is not code-signed, so the first time you start it Windows
SmartScreen may say **"Windows protected your PC"**. Click **More info**,
then **Run anyway**.

On Windows 11 24H2 and later, Windows gives apps the Wi-Fi list only
with location permission. If it is off, AirRing says so and shows how to
turn it on: see [Location permission](#location-permission).

To check that your copy is the one GitHub Actions built from this
repository:

* compare its SHA-256 with the `AirRing.exe.sha256` file next to it in the
  release (PowerShell: `Get-FileHash .\AirRing.exe`), or
* verify its build provenance attestation with the
  [GitHub CLI](https://cli.github.com/):

  ```text
  gh attestation verify AirRing.exe -R dimanester/airring
  ```

## Features

* **The airspace as a ring.** Band sectors clockwise from 12 o'clock;
  inside a band the angle is the frequency, so a 20 MHz network is a
  narrow hill and a 160 MHz one a wide hill that covers eight channels.
  Busy parts of a band get more room and empty ones shrink. Color by
  network name, by security or by Wi-Fi generation.
* **A table next to the ring**: network name, BSSID and vendor, band,
  channel and width, signal, security, Wi-Fi generation, load and last
  seen. Sortable, searchable, columns to show or hide, optionally grouped
  by network name. Selecting in one view selects in the other.
* **Signal history** of your connection and of up to 8 pinned access
  points over the last 1, 5, 15 or 30 minutes, and a **walk mode** with a
  large readout for walking around with a laptop to find a better spot.
* **Channel advice** per band: the quietest channels for your router at
  its channel width, with the reason ("6 APs overlapping, 1 strong") and
  caveats such as DFS.
* **Details** of each access point in its tooltip: channel and center
  frequency, signal and quality, security (WPA2, WPA3, transition mode,
  PMF), standard, spatial streams, country, clients and channel load
  when the router reports them, WPS name, when it was first and last
  heard.
* **Export** of the table as CSV or JSON. The CSV is safe to open in
  Excel.
* **Command line** for scripts: `AirRing.exe --cli` with table, JSON or
  CSV output, a watch mode and the channel advice.
* **Windows 11 look**: light and dark themes follow Windows, English and
  Ukrainian follow the Windows language (both can be changed in
  Settings).

![The same airspace in the dark theme with the Ukrainian interface](docs/screenshots/main-dark-uk.png)

## What AirRing does and does not do

AirRing uses only the Windows Native Wi-Fi API (`wlanapi.dll`). It:

* reads the list of access points that Windows keeps for the Wi-Fi
  adapter, and the state of your own connection;
* asks Windows for a new scan every few seconds (every 5 s by default;
  2, 10 or 30 s in the toolbar). Windows sends the same probe requests
  for its own Wi-Fi list about once a minute anyway.

It does **not**:

* send anything over any network: no telemetry, no update checks, no
  crash reports, no online lookups. The vendor names come from the IEEE
  table built into the exe. The only internet links in the program
  (the project page in About, the Support links, Microsoft's page on the
  location permission) open in your browser when you click them;
* connect to or disconnect from a network, read your saved Wi-Fi
  profiles or passwords, or change any Windows, adapter or router
  setting;
* need or ask for administrator rights.

You can check the first point yourself: the exe does not import any
networking library (`ws2_32.dll`, `winhttp.dll`, `wininet.dll`,
`dnsapi.dll` and the like). In a Developer PowerShell,
`dumpbin /imports AirRing.exe` lists every DLL it uses; with WSL or
mingw-w64, `objdump -p AirRing.exe | grep "DLL Name"` does the same. The
release workflow fails a build that imports one
([scripts/check-exe-imports.sh](scripts/check-exe-imports.sh)).

Your settings, pins and labels stay in `%APPDATA%\AirRing`. If AirRing
crashes, it leaves a short note in `%TEMP%\airring-crash.txt` (version
and place in the code, no network names); nothing is sent anywhere.
[SECURITY.md](SECURITY.md) lists every Windows call AirRing makes, the
trust model and how to report a vulnerability.

## Location permission

Nearby Wi-Fi networks can tell where a computer is (that is how phones
find their position indoors). So since **Windows 11 24H2** Windows treats
the Wi-Fi list as location data: an app gets it only when location
services are on and desktop apps may use your location. Windows 10 and
earlier Windows 11 versions do not ask.

When the permission is off, AirRing shows a screen that says so instead
of the ring ("Windows does not let AirRing read the Wi-Fi list"). To
allow it:

1. Click **Open location settings** on that screen (or open
   **Settings > Privacy & security > Location**).
2. Turn on **Location services**.
3. Turn on **Let desktop apps access your location**.
4. Back in AirRing, click **Try again**.

AirRing only opens that Settings page; it never changes the setting
itself, and it does not look up your location. While it runs, Windows
may show the location icon in the taskbar and list AirRing under recent
location activity: that is Windows counting the Wi-Fi scan as a location
use. Microsoft explains the change in
[Changes to API behavior for Wi-Fi access and location](https://learn.microsoft.com/windows/win32/nativewifi/wi-fi-access-location-changes).

## Usage

Start `AirRing.exe`. The first scan takes a few seconds; then the ring,
the table and the history update after every scan. **Pause** (Space)
freezes the view, **Scan now** (F5) asks for a scan at once.

### The ring

![The tooltip of an access point on the ring in the dark theme: BSSID and vendor, channel, center frequency, signal, security, standard and more](docs/screenshots/tooltip-dark.png)

* **Sectors** are the bands: 2.4 GHz, 5 GHz and, when your adapter may
  support it or a 6 GHz network is heard, 6 GHz. The band chips in the
  toolbar (All, 2.4, 5, 6) give one band the whole ring.
* **Angle is frequency.** The small numbers on the inner scale are the
  channel numbers. In 5 GHz the DFS channels (52 to 144) are tinted.
* **Each hill is one access point** (one BSSID: a router with two bands
  or a guest network has several). Its width is the channel width
  (20 to 320 MHz), its height the signal: −95 dBm at the inner edge,
  −30 dBm at the outer edge, with a level scale at 12 o'clock.
  Where hills overlap, those networks compete for airtime.
* **The center** shows your connection: the network name, its signal in
  dBm, band, channel and width, the link rates, and the verdict on your
  channel ("Your channel is fine" or a better channel).
* Hover a hill for all its details, click to select it in the table,
  double click to pin it to the history, right click for the menu (copy
  the name, BSSID or row, pin, set a label, hide).

### The table

Click a column header to sort, right click it to show or hide columns
(Load is hidden by default) or to group the access points by network
name. The search box (Ctrl+F) matches the name, BSSID, vendor, band,
channel, security, standard and your labels. Networks that do not
broadcast their name show as **‹hidden›**. Access points the last scan
did not hear are dimmed, then dropped after a minute (Settings: keep
unheard access points 30 s to 5 min).

### Signal history and walk mode

![Walk mode: a large dBm readout of the connected access point with its quality word and minimum, average and maximum, next to the history graph](docs/screenshots/walk-light.png)

The graph at the bottom follows your connection, the access points you
pinned (double click, Enter or the menu's **Pin to history**; up to 8)
and the selection, over 1, 5, 15 or 30 minutes. Shaded bands behind the
lines mark the signal quality, from excellent to poor.

**Walk** turns on a large readout of the selected (or connected) access
point with minimum, average and maximum: carry a laptop around and watch
the number to find where the signal is best. Lower the scan interval to
2 s for a faster reading.

### Channel advice

![The channel advice card: "Your channel 44 is fine", then the best channels per band with score bars, reasons and a DFS chip; the hovered candidate is outlined on the ring](docs/screenshots/advice-light.png)

The **Best channels** card in the left panel (the lightbulb in the
status bar shows or hides it) first says whether your channel is fine or
another one would be clearly quieter, then lists the three best channels
per band at your network's width with a bar (shorter is quieter) and the
reason. Hover a candidate to see it outlined on the ring.

Read it as an **estimate from what this PC hears**. Your router may hear
other networks than your PC does, and the score knows nothing about
non-Wi-Fi interference (microwave ovens, baby monitors). Caveats are
marked: a **DFS** channel makes the router listen for radar for about a
minute before it uses it and move away when it hears one; channels
**12 and 13** are not seen by devices set to US rules, so they are never
recommended first. AirRing never changes the router: to switch channels,
use your router's Wi-Fi settings.

### Export

The **Export** button (the disk icon in the toolbar) saves the table as
it is shown (with the current search and band filter) as CSV or JSON.
The CSV has a fixed header and neutralizes cells that could start a
spreadsheet formula; names that do not display exactly (invalid UTF-8,
invisible characters) also come as hex in `ssid_hex`.

### Command line

```text
AirRing.exe --cli [options]       scan and print the access points
AirRing.exe --cli --help          all options

--json | --csv            output format (default: a table); with --watch,
                          JSON is one object per line
--advice                  the best channels per band instead of the list
--band <2.4|5|6>          only this band
--interface <name|id|#>   the Wi-Fi adapter (see --list-interfaces)
--no-scan                 read the list Windows holds without asking for a scan
--watch <seconds>         keep scanning and print a report every <seconds>
--count <n>               with --watch: stop after <n> reports
--all                     also list access points missing from the latest
                          scan, and every channel option with --advice
--demo                    the simulated airspace of the screenshots
```

Examples:

```text
AirRing.exe --cli                          a table sorted by band, channel and signal
AirRing.exe --cli --advice                 the best channels per band
AirRing.exe --cli --band 5 --json > 5ghz.json
AirRing.exe --cli --watch 10 --csv > log.csv
```

Exit codes: 0 done, 1 could not run (no Wi-Fi adapter, the interface
was not found), 2 usage error, 3 Windows denies access (location
permission, see above), 130 interrupted with Ctrl+C.

`AirRing.exe` is a GUI program that attaches to the calling console.
cmd.exe does not wait for it: use `start /wait AirRing.exe --cli ...` or
redirect the output to a file; in PowerShell, pipe it (`| Out-String`).
The console build `airring-cli.exe` (see [Build from source](#build-from-source))
has neither quirk.

`AirRing.exe --demo` opens the window on the simulated apartment building
from the screenshots, without any Wi-Fi access; `--demo=crowded` has four
times as many access points.

### Keys

| Key | Action |
|---|---|
| F5 | Scan now |
| Space | Pause / Resume |
| ↑ / ↓ | move the selection in the table |
| Enter, double click | pin to / unpin from the history |
| Ctrl+C | copy the BSSID of the hovered or selected access point |
| Ctrl+F | search (Esc clears it) |
| Esc | clear the selection |

## FAQ

**Why does Windows ask for my location?** Since Windows 11 24H2 the list
of nearby Wi-Fi networks counts as location data, because it can reveal
where you are. AirRing needs that list and nothing else; it does not
look up or store your location. See
[Location permission](#location-permission).

**Why are there no 6 GHz networks?** 6 GHz (Wi-Fi 6E and Wi-Fi 7) needs
all of: an adapter that supports it, a driver that enables it, Windows 11
(Windows 10 does not use 6 GHz), and a router nearby that transmits on
it. The adapter card in the left panel says "no 6 GHz" when the adapter
certainly has none; "6 GHz: possible" means it is a Wi-Fi 6 or 7 adapter,
which may or may not include 6 GHz. Settings > 6 GHz sector can always
show or always hide that part of the ring.

**Why does my phone show a different signal?** Every device has its own
antennas and its own place in the room, and phones usually show bars
rather than dBm. Even on one PC the value is what the adapter's driver
reports, and drivers differ. Compare values from the same device over
time, not across devices.

**Why does the list update only every few seconds?** A scan visits every
channel and takes Windows about 1.5 to 3.5 seconds; requests made during
a running scan are merged into it. The default interval is 5 s, the
shortest 2 s. When a scan does not finish in time, the status bar says
the list is "from the cache" (the previous scan's result).

**Why are some networks shown as ‹hidden›?** Their routers do not
broadcast a name. A name shows up if the adapter hears it in an answer to
a device that asked for that network by name; otherwise only the BSSID,
channel and signal are known.

**Is it safe? Does it send my data anywhere?** AirRing only reads what
Windows already hears and sends nothing over any network; see
[What AirRing does and does not do](#what-airring-does-and-does-not-do)
and how to check it. The source and the build are public.

**Does it need administrator rights?** No. It runs as a standard user.

**My antivirus or SmartScreen warns about it.** SmartScreen warns about
every new unsigned exe until enough people have run it: **More info >
Run anyway**. Antivirus engines sometimes flag unsigned tools they have
not seen before. Microsoft Defender found nothing in a local scan of the
0.1.0 release build ([details](crates/app/README.md#defender-scan-m4));
other antivirus engines were not checked. You can check that your
copy is the published build (SHA-256 and attestation, see
[Download](#download)) or build it yourself from source.

## Known limitations

* **Measured on one PC.** Real-hardware tests ran on one Windows 11 PC
  with a dual-band (2.4 and 5 GHz) Wi-Fi 5 adapter, not connected to
  Wi-Fi, with a handful of networks nearby. Reports from other adapters
  and Windows 10 are welcome.
* **6 GHz and Wi-Fi 7** are covered by synthetic tests only (parsed from
  generated beacon data); no real 6 GHz network has been seen yet.
* **The "location denied" and "connected to Wi-Fi" paths** were checked
  in the simulator only (turning location off on the test PC would have
  changed a setting).
* **The scan rhythm is up to Windows.** It merges requests and sometimes
  answers late; AirRing then shows the previous list and says so.
* **Hidden networks** show without a name unless the name is overheard.
* **Signal values come from the driver.** Different adapters report the
  same signal differently, and the channel advice only knows what this
  PC hears.
* **No channel utilization of its own.** Without monitor mode (which
  needs a special driver) AirRing cannot measure how busy a channel
  really is; it uses the load that some routers announce.

## Support

If AirRing helped you, you can support my open-source work ☕: by card,
Apple Pay or Google Pay from any country via a
[Monobank jar](https://send.monobank.ua/jar/4w6egVrfe2), or with crypto
(USDT TRC-20, BTC): see
[DONATE.md](https://github.com/dimanester/.github/blob/main/DONATE.md).
The same channels are in the app (♥ Support, at the bottom of the left
panel or in Settings); it opens nothing by itself and makes no network
requests.

Bug reports and ideas are welcome in
[Issues](https://github.com/dimanester/airring/issues).

## Build from source

AirRing is written in Rust and cross-compiled for Windows from Linux or
WSL with mingw-w64. `rust-toolchain.toml` pins the compiler; rustup
installs it on first use.

```bash
sudo apt install gcc-mingw-w64-x86-64                      # linker and windres
cargo build --release --locked --target x86_64-pc-windows-gnu -p airring
# -> target/x86_64-pc-windows-gnu/release/airring.exe (single portable exe)
cargo build --release --locked --target x86_64-pc-windows-gnu -p airring-engine --bin airring-cli
```

`.cargo/config.toml` links statically with mingw-w64 (no extra DLLs) and
sets `scripts/winrun.sh` as the runner, so `cargo run` / `cargo test` with
`--target x86_64-pc-windows-gnu` execute on the Windows host when building
from WSL. `airring-cli.exe` is the same command line as a console
program.

Releases are built by [GitHub Actions](.github/workflows/release.yml) from
a version tag on a main commit that passed CI: the same build, a check that
the exe imports only system DLLs, a SHA-256 file and a build provenance
attestation. See [CHANGELOG.md](CHANGELOG.md) for what changed.

## Development

### Test

```bash
cargo test --workspace                                                  # Linux
AIRRING_WIN_FIXED=1 cargo test --target x86_64-pc-windows-gnu -p airring-win   # Windows host
AIRRING_WIN_FIXED=1 cargo test --target x86_64-pc-windows-gnu -p airring       # Windows host
```

The Windows host tests only read (interfaces, the list, the connection);
`AIRRING_WLAN_TESTS=1` adds one real scan (`crates/win/README.md`). CI
runs rustfmt, clippy (Linux and the Windows target) and the Linux tests,
builds both exes and checks their imports
([ci.yml](.github/workflows/ci.yml)). The 802.11 element parser and the
Windows list parser are fuzzed in the Linux tests, and hostile network
names (terminal escapes, bidi and invisible characters, formulas) are
tested through the whole path to the screen, the terminal and the files.

`--demo` runs the real scan loop over a simulated apartment building
(about 40 access points on 2.4, 5 and 6 GHz with invented names): that is
what the screenshots show. The GUI has a scripted test harness
(`--demo --script` / `--script-file`, see
[crates/app/README.md](crates/app/README.md)) that injects input, takes
screenshots of its own window and dumps the state as JSON. Scripted runs
never touch the user's settings or clipboard and never launch anything.

### Layout

| Crate | What |
|---|---|
| `crates/core` (`airring-core`) | platform-independent: channels and bands, the 802.11 element parser, the access point model and merge, history, channel advice, MAC vendors, export, the demo airspace |
| `crates/win` (`airring-win`) | Windows primitives: the Native Wi-Fi API (read-only), the location permission check, shell helpers |
| `crates/engine` (`airring-engine`) | the scan loop over a `Backend` trait (Windows or simulator) and the CLI |
| `crates/app` (`airring`) | the GUI exe (eframe/egui on Direct3D 12) with the ring |

[SPEC.md](SPEC.md) is the original design document and the cross-crate
contracts; each crate's README has its design notes and measurements.

## License

[MIT](LICENSE) © 2026 Dmytro Nesterenko
