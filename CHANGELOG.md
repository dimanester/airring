# Changelog

All notable changes to AirRing are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-04

First public release: a Wi-Fi analyzer for Windows 10 and 11 (x64) that
draws the airspace as a ring of channels. A single portable exe, no
installer, no administrator rights, no network use.

### Added

- **The airspace as a ring**: 2.4, 5 and 6 GHz sectors, the angle is the
  frequency, every access point a hill as wide as its channel and as tall
  as its signal. Busy sub-bands get more room and empty ones shrink; the
  6 GHz sector shows when the adapter may support it or a 6 GHz network
  is heard. Color by network, security or Wi-Fi generation; the band chips
  give one band the whole ring.
- **Your connection in the center**: network, signal, band, channel and
  width, link rates and a verdict on your channel.
- **Access point table**: name, BSSID and vendor (IEEE table built in),
  band, channel, width, signal, security (WPA2/WPA3, transition mode,
  PMF), Wi-Fi generation, BSS load and last seen. Sortable, searchable,
  columns to show or hide, grouping by network name; one menu on the
  ring and the table to copy, pin, label or hide an access point.
- **Signal history** of the connection and up to 8 pinned access points
  over 1 to 30 minutes, and a **walk mode** with a large readout and its
  minimum, average and maximum.
- **Channel advice** per band at your network's width, with reasons, DFS
  and channels 12-13 caveats, and a clear "estimate from what this PC
  hears" note. It never changes the router.
- **Location permission screen** for Windows 11 24H2 and later: why
  Windows asks, which switches to turn on, a button that opens the
  Settings page (AirRing never changes it).
- **Export** of the table as CSV or JSON; CSV cells that could start a
  spreadsheet formula are neutralized.
- **Command line**: `AirRing.exe --cli` with table, JSON or CSV output,
  `--watch`, `--advice`, `--band`, `--list-interfaces` and documented exit
  codes.
- **Ukrainian and English** interface, light and dark themes following
  Windows, Windows 11 look.
- **Demo mode** (`--demo`, `--demo=crowded`): a built-in synthetic
  apartment building, no Wi-Fi access at all.

### Security

- Read-only by construction: only scan and read calls of the Native
  Wi-Fi API; no networking DLL is imported (checked in CI and release).
- Network names are untrusted input: control, bidi and invisible
  characters are shown as visible escapes in the window, the terminal
  and the files; the parsers of the radio data are bounded and fuzzed.

### Notes

- Tested on real hardware on one PC with a dual-band adapter; 6 GHz,
  Wi-Fi 7, a connected adapter and the denied location permission are
  covered by synthetic tests and the simulator: see
  [Known limitations](https://github.com/dimanester/airring#known-limitations).

[Unreleased]: https://github.com/dimanester/airring/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/dimanester/airring/releases/tag/v0.1.0
