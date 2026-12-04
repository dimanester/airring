# airring (GUI)

The AirRing window: the Wi-Fi airspace as a ring of channels (the angle is
the frequency: 2.4 GHz, 5 GHz and, when relevant, 6 GHz sectors) next to an
access point table, with a signal history graph under them, a toolbar, a
left panel and a status bar. Built on eframe/egui 0.37 (wgpu on Direct3D 12,
4× MSAA) with RingScan's Windows 11 look (Segoe UI Variable, Segoe Fluent
Icons, light/dark following the system), Ukrainian and English. The data
comes from `airring-engine`'s scan loop (Windows' WLAN API, or the
simulator with `--demo`), OS integration from `airring-win`. The design is
SPEC.md §1.4.

The window only reads what the adapter hears: it never connects,
disconnects, changes profiles or settings, and it opens no sockets.

## Command line

```text
airring.exe                     the window (watches the airspace from the start)
airring.exe --cli ...           headless scan (airring-engine's CLI; --cli --help)
airring.exe --demo[=STATE]      the simulated demo airspace (no Wi-Fi calls at all);
                                STATE: consent-denied | no-adapter | gone
                                       | crowded (four times the access points)
                                       | no-6ghz (no 6 GHz adapter or access point)
airring.exe --demo --script "CMDS"   UI test harness (below); --script-file FILE
airring.exe --live --script-file FILE  the harness on the real adapter (development)
```

Scripts need `--demo`, so a scripted run never touches the real adapter,
unless `--live` asks for exactly that (and then `--demo` is refused).
A `--live` run uses the real scan loop with the same sandbox (throwaway
settings, no clipboard, links only recorded); its `log` dump leaves out
everything that names the airspace: BSSIDs (`order` becomes a count,
`selected`/`hovered`/`connected` keep band, channel and level only), the
per-access-point probes, copied text, the label being edited and the
window title (the connected network's name), all as `"<redacted>"`.
`shot` still works there; such screenshots show real names and stay out
of the repository (`shots/live/`, git-ignored).
`--cli` runs before any window exists; `console.rs` attaches to the parent
console (or creates one) unless the output is redirected. A panic leaves a
short note in `%TEMP%\airring-crash.txt` (version, thread, place, and the
message only when it is a constant: a formatted one may quote a network
name, so it is withheld; local only) before the release build aborts.
Help and usage errors are written without `println!`, so a closed pipe
does not panic.

## Using it

| Input | Action |
|---|---|
| click an arc on the ring / a row | select (the other side follows; the table scrolls to the row) |
| click on empty ring | clear the selection |
| double click on an arc, Enter | pin to / unpin from the history graph |
| right click on an arc / a row | the access point menu (below) |
| ↑ / ↓ | move the selection in the table's order |
| Ctrl+C | copy the BSSID of the hovered or selected access point |
| F5 | Scan now |
| Space | Pause / Resume |
| Ctrl+F | the search box (Esc in it clears it) |
| Esc | clear the selection |

The access point menu (one menu for the ring and the table, RingScan's
`item()` helper, `actions::ap_menu`): Copy › Network name / BSSID / Row ·
Pin to history (disabled when 8 are pinned) or Unpin · Set label… · Hide.
While a dialog is open (label, confirmation, Support, About) none of the
shortcuts act on what is behind it.

**Toolbar**: left panel toggle; the interface chip (adapter description; a
picker when there are two or more adapters, `Action::SetInterface`);
Pause / Resume; Scan now; the interval (2 / 5 / 10 / 30 s); the band chips
All / 2.4 / 5 / 6 (6 only when the 6 GHz sector shows); on the right the
search box (name, BSSID with or without separators, vendor, band, channel
number, security, standard, the user's labels), the color mode (Network |
Security | Generation), Export (CSV or JSON of the table as shown through
`core::export`, the `rfd` save dialog on a thread; scripts write to
`%TEMP%\airring-dev`), the settings popup and the table toggle. What
fits is measured each frame (`toolbar_fit`): Pause and Export drop their
labels first (at 1360 pt with the 6 GHz chip and a long adapter name they
are icons), then the interval chips go (the settings popup keeps the
choice), the color modes become a menu, and the adapter chip narrows to
its icon.

**Settings popup** (gear): language, theme; scanning: interval, start
paused, how long unheard access points stay (30 s / 1 / 2 / 5 min), show
access points the last scan did not hear; view: history window (1 / 5 / 15
/ 30 min), the 6 GHz sector (Automatic: when the adapter may support 6 GHz
or a 6 GHz access point is heard / Always / Never), group by network name;
labels and pins: show hidden access points again, forget labels and pins…
(confirmed); Support, About (version, OUI data date with the IEEE
attribution, licenses, the project link) and the version. The popup takes
its content's measured height and scrolls only when the window is lower.

**Left panel** (248 pt, resizable 220–360, can be hidden): the Wi-Fi adapter
card (description, state, "6 GHz: possible" / "no 6 GHz"), the connected
network card (SSID, dBm with a bar, band · channel · width, ↓/↑ rates,
security, standard; "Not connected to Wi-Fi" otherwise), the access points
per band, the legend of the color mode (the 8 most frequent names and
"hidden network", or the security classes, or the generations, with
counts), the **channel advice card** (toggleable) and a small "♥ Support"
link at the bottom. Everything above the link scrolls and fades out at a
cut edge.

**Small windows.** The ring keeps an outer radius of 150 pt down to the
smallest window (820 × 560): the panels yield first, the left panel to
200 pt, the table to 268 pt (Network, Channel and a compact Signal column
with a dot instead of the bar) and the history to its 120 pt minimum;
the widths and the height the user set come back with the room.

**Access point table** (600 pt by default, resizable, can be hidden):
virtualized (`show_rows`, 26 pt rows), columns Marker (connected / pinned
markers and the color swatch) · Network (‹hidden› muted, the user's label)
· BSSID · Vendor (short name or "randomized") · Band · Channel · Width ("?"
when unknown) · Signal (dBm and a bar) · Security · Generation · Load (BSS
load %, hidden by default) · Last seen. A click on a header sorts (again:
reverses); the header's context menu shows and hides columns and switches
"group by network name" (all persisted). Groups are collapsible lines
("Name · 3 access points"). Stale rows are dimmed. On a narrow panel the
less important columns step aside for that frame (the sort column last;
the header menu marks them "no room": Load, Band, Last seen, Vendor,
Generation, BSSID, Width, Security, then the marker, so the default
width shows Network, Channel, Width, Signal and Security and about 200 pt
more bring back BSSID, Vendor and Generation; at 1360 × 840 the ring gets
the larger share); turning a column on widens the panel once so it shows
(up to 60 % of the window; a drag may go to 70 %, the ring keeps 300 pt).

**Signal history** (bottom, under the ring and the table; 210 pt,
resizable 120–420, toggleable): dBm over the history window for the
connected access point, the pinned ones and the selection; header with
the Walk toggle, the window choice and a close button.

**Status bar** (30 pt): state ("Scanned 5 s ago", "Paused", "Waiting for the
first scan…", "No location access", ...), "(from the cache)" when Windows
did not finish the scan in time, "Showing 3 of 39" while a search or band
chip filters, "23 networks · 41 access points · 2 hidden" (shortened before
it would run under the buttons), the notes of the scan loop (a warning
button with a popup) and the toggles of the left panel, the advice card,
the history and the table.

**Status screens**, in place of the ring, the table and the graph:

* *location consent* (Windows 11 24H2 and later give the Wi-Fi list only
  with location permission): what AirRing reads and why Windows asks, the
  two switches to turn on, "Open location settings"
  (`airring_win::wlan::open_location_settings` on the shell thread), "Try
  again", "AirRing sends nothing anywhere" and a "Why does Windows ask?"
  link (learn.microsoft.com, allowlisted);
* *no Wi-Fi adapter* and *the adapter is gone* (turned off, unplugged,
  airplane mode), each with "Try again".

Before the first snapshot the ring's center says "Nothing heard yet" and
the table "Nothing heard yet".

## The scan loop

`app/monitor.rs`. The loop starts with the window (paused at once when
"Start paused" is on) on `WinBackend`, or on
`SimBackend::demo_realtime(1)` with `--demo` (with a second, disconnected
demo adapter; `=consent-denied`, `=no-adapter` and `=gone` (the adapter
disappears after 4 s) switch the simulator's states; `=crowded` and
`=no-6ghz` reshape its list through a small wrapper backend, `Shaped`).
The first snapshot
arrives after the simulator's 1.5 s scan. A forwarding thread moves the
engine's events into the app's bounded channel (`APP_QUEUE`, 64; a
snapshot that finds it full is dropped, other events wait) and calls
`request_repaint`, so an idle window draws a frame per event and
otherwise only the status bar's once-a-second tick. The app drains the
channel in `eframe::App::logic`, which eframe also runs while the window
is minimized (no `ui` then), so the history has no hole and nothing
piles up. The settings follow at the end of each frame: the
interval (`MonitorHandle::set_interval`), the interface, the stale age (the
engine keeps entries for 5 min; the view drops the older ones, so the
setting needs no restart). "Try again" asks the loop for a scan at once; in
the demo it also clears the simulated trouble. Windows' own loop retries
on its own as well (consent every round, no adapter every 10 s).

`model::AirView` applies the events: `Started` (interfaces, active),
`Snapshot` (rows rebuilt from the merged set, the core `History` fed with
the fresh entries, 30 min kept), notes (8 at most, distinct), the consent,
no adapter and gone states (gone stays when "no adapter" follows it),
pause. The view's serial changes with everything drawn, and keys the
filter, sort and grouping caches of the app and the ring's cache.

Pins (8 at most), labels (256 at most, 40 characters) and hidden access
points (256) live in the settings (`%APPDATA%\AirRing\data\app.ron` through
eframe's storage; scripted runs use `%TEMP%\airring-dev\script-state.ron`,
wiped at start unless `AIRRING_KEEP_STATE` is set).

## M3 contracts

The ring, the history graph and the advice card sit behind these
contracts (M2's placeholders, filled in by M3); the app talks to them
only through these types. Each module's docs describe the drawing.

### Ring (`ring/mod.rs`, app side `app/ring_view.rs`)

```rust
pub fn show(ui: &mut Ui, state: &mut RingState, inp: RingInput<'_>) -> RingOutput
```

* `RingState` (kept by the app): the arcs and the hit index, rebuilt when
  the view's serial, the filter serial, the color mode, the band chip, the
  theme or the 6 GHz sector change; the RSSI each arc was drawn at (for
  the 0.25 s ease); `stats()` for the harness log.
* `RingInput`: `view: &AirView` (rows and `view.bss()`, `serial()`,
  `find(bssid)`, `connected()`), `pal`, `tr`, `color_mode`, `band` (the
  chip: other bands are not drawn), `six` (draw the 6 GHz sector),
  `selected`, `hovered_from_table` (the table's or the graph's hover),
  `matches: Option<&[bool]>` (which rows match the search, aligned with
  `view.rows()`; the others are dimmed; `None` = no search), `hidden` (not
  drawn), `show_stale`, `matches_serial` (changes with the three), `label`
  and `age` (tooltip), `animate`, `popup_was_open` (the click that closes
  a menu must not also select). M3 added `six_always` (the 6 GHz setting
  is Always), `pinned` (tooltip), `verdict` (the center disc's advice
  line, worded by the app) and `advice_hover` (the advice card's hovered
  candidate, outlined on the ring).
* `RingOutput`: `rect`, `hovered` (the table and the graph highlight it),
  `clicked: Option<RingHit>` (`Ap(bssid)`, `Center`, `Empty`),
  `double_clicked`, `context` (a secondary click on an arc: the app fixes
  the menu target and attaches the shared menu to `response`), `response`,
  `probes: Option<RingProbes>` (`point("center")`, `point("ap:<BSSID>")`,
  `point("sector:2.4|5|6")`).
* The ring never changes app state and never starts anything.

As built (M3, `ring/`): `layout` maps frequency to angle: band sectors
clockwise from 12 o'clock (a gap at the top for the level scale; a band
chip gives one band the whole circle). 6 GHz takes a share that follows
its activity (`layout::six_share`, M4): 12 % of the circle with one
access point (or none, with the setting on Always), growing with every
further one, the faster the quieter 2.4 and 5 GHz are, up to 40 %; 2.4
and 5 GHz share the rest 35 : 65 (the demo: about 19 / 28 / 53 %). Each
band is split into sub-band spans so empty ones shrink to a small slice
and busy ones grow (5 GHz U-NII-1/2/2e/3, 6 GHz U-NII-5 in three 160 MHz
pieces and U-NII-6/7/8; the rarely used ranges take no room unless
used); the layout eases over 0.3 s when the activity changes.
`geometry`: the level curve (−95 dBm at the inner track, −30 dBm at the
edge, `x^0.75`), hills as polar trapezoids with flanks of w/8 and a soft
shoulder, clipped at span joins and band edges (a straight radial edge
there, never a shoulder sweeping into the next span), the hit test (5 MHz
buckets → the nearest outline above the pointer). `mesh` tessellates into one cached mesh,
`labels` places names (tangential or radial, never overlapping) and the
inner channel numbers, `paint` draws the track, DFS tint, level circles
and scale, band rims, the scan pulse (0.6 s), the advice candidate and
the center disc, `tooltip` every field. No frame is requested at rest.
A small ring (outer radius under 130 pt) leaves out the scales and the
names. At the engine's cap of 1024 access points
(`app::tests::a_full_set_of_access_points_stays_fast`) a snapshot's
frame takes about 7 ms (the hill mesh 3 ms) and a resting frame 0.6 ms
(release test build on the Windows host, headless); a scripted run adds
about 60 ms to a snapshot's frame for the probe points.

### History (`history_view.rs`, app side `app/history.rs`)

```rust
pub fn show(ui: &mut Ui, inp: &HistoryInput<'_>) -> HistoryOutput
```

* `HistoryInput`: `history: &History` (core; engine-clock samples),
  `series: &[Series]` (`bssid`, `name`, `color`, `connected`; the app passes
  the connected access point first, then the pins, each a distinct
  palette hue), `now_ms` (the latest snapshot's engine time: the right
  edge), `window_ms` (the setting), `gap_ms` (samples further apart break
  the line: three intervals + 2 s), `selected`, `hovered`, `pal`, `tr`.
* `HistoryOutput`: `rect`, `hovered` (a line within 6 pt or a legend
  entry; the ring and the table highlight it), `clicked` (the app selects
  it).

As built (M3): quality bands with their words in a gutter right of
the plot (M4: no line crosses them), a level grid, a time axis that
slides with a 0.45 s ease, lines broken at gaps, the focused line bold
with a fill under it, a hover crosshair with value bubbles, a legend of
chips (click selects, ✕ unpins, the pin pins the selection) and the walk
mode (a big readout of the selected or connected access point, its
quality word, min / average / max; the number shrinks so the spread
line stays in view from a 140 pt block up). `HistoryInput` gained `walk` and
`pins_full`, `HistoryOutput` `pin`, `unpin`; probes `history:<BSSID>`,
`history:<BSSID>:unpin|pin`, `history-walk`.

### Advice (`advice_view.rs`)

```rust
pub fn show(ui: &mut Ui, inp: &AdviceInput<'_>) -> AdviceOutput
```

* `AdviceInput`: `advice: Option<&Advice>` (the latest snapshot's, computed
  by the engine over the fresh entries with the own network excluded),
  `band` (the chip: only that band's block), `six`, `pal`, `tr`.
* `AdviceOutput`: `hovered: Option<(Band, FreqRange)>` (the candidate under
  the pointer; M3's ring may highlight it).

As built (M3): the verdict box first (from the snapshot's
`advice.verdict` with the view's hysteresis: "Your channel 44 is fine",
"Channel 36 (80 MHz) would be quieter" with the estimated gain and the
candidate's caveats, or what to read the list as when not connected),
then per band the three best channels at the ranked width (the own one
added when it ranks lower, titled with the own primary channel), a score
bar relative to the band (M4: its length is the score over the band's
busiest option, at least 2.0 so a quiet band keeps short bars; green when
quiet or within 1.35× of the band's quietest option, red only when both
3× off and busy, amber between), caveat chips (DFS, not all devices,
1/5/9/13) with tooltips, the reason in words (wrapped, never cut), a calm
note when even the quietest option is busy ("Every channel in this band
is busy. Channel 11 is the least crowded of those without caveats.";
probe `advice-busy-<band>`), "Show all (N)" with the other widths, and a note
that this is an estimate from what this PC hears. The core ranks
candidates with caveats down (DFS and 5/9 only when twice as quiet),
never puts 12–13 first, and offers 6 GHz above channel 93 only where the
area shows the whole band is open.

### Layout

Ring in the center, table on the right, history at the bottom under both
(collapsible through its close button and the status bar toggle), and the
**advice as a card in the left panel**, toggleable (`settings.advice_panel`,
the status bar's lightbulb, `panel advice on|off`): it reads next to the
connected network card it is about, and keeps the ring's area free.

## Test harness

`--demo --script "cmd; cmd; ..."` (or `--script-file`) drives the real app
through egui's input pipeline, as in RingScan: OS input is dropped,
scripted pointer and keyboard events are injected in `raw_input_hook`,
screenshots go through `Context::request_screenshot` (the app's own frame,
never the desktop) and are saved as PNG. Coordinates are egui points.
Scripted runs are sandboxed: throwaway settings, copies go to the log
instead of the clipboard, links and the Settings page are only recorded.

| Command | Effect |
|---|---|
| `wait <sec>` / `wait-snapshot [n] [timeout]` | let frames run / until `n` snapshots in total were applied |
| `size <w> <h>` | resize the window |
| `move`, `click`, `dblclick` with `x y` or `@probe` (`click` takes `left`, `right` or `middle`); `scroll dy` | pointer |
| `key <Name> [ctrl] [shift] [alt]`, `type <text>` | keyboard |
| `shot <file.png>` | screenshot (the script waits until it is written) |
| `lang uk\|en\|auto`, `theme light\|dark\|system`, `color ssid\|security\|generation` | settings |
| `band all\|2.4\|5\|6`, `filter <text>` | band chips, search box |
| `select <BSSID>\|<n>\|none` | selection (`n`: row in the table's order) |
| `pause [on\|off]`, `scan` | Pause / Resume, Scan now |
| `pin`, `unpin`, `hide` with `<BSSID>\|<n>`; `label <BSSID>\|<n> [text]`; `unhide-all` | pins, labels, hidden |
| `export <file.csv\|.json>` | export without the dialog (a bare name goes to `%TEMP%\airring-dev`) |
| `panel left\|table\|history\|advice on\|off` | panels |
| `set interval\|history\|stale\|show-stale\|six\|group\|pause-on-start\|column\|sort …` | more settings (`column <key> on\|off`, `sort <key> [asc\|desc]`) |
| `sim normal\|consent-denied\|no-adapter\|gone\|crowded\|no-6ghz` | restart the simulator in that state (`crowded`: the demo's access points four times over; `no-6ghz`: the adapters have no 6 GHz and the 6 GHz entries are left out, so 2.4 and 5 GHz share the ring) |
| `log <file.json>` | state dump (below) |
| `idle <sec>` | the harness stops driving frames; the log's `idle` has the frames drawn meanwhile, the CPU time and egui's repaint causes |
| `quit` | close (scripts also stop after 600 s) |

Probes: `@ap:<BSSID>`, `@ap:<n>` (an arc on the ring; `n` = row in the
table's order), `@center`, `@row:<BSSID>`, `@row:<n>` (a visible table
line) and `@btn:<name>`:

* toolbar: `panel-left`, `iface` (its picker: `iface-<i>`), `pause`,
  `scan`, `interval-<i>`, `band-<i>`, `search`, `search-clear`,
  `colors-<i>`, `export` (`export-csv`, `export-json`), `settings`,
  `panel-right`;
* the settings popup: `lang-auto|uk|en`, `theme-system|light|dark`,
  `set-interval-<s>`, `set-pause-on-start`, `set-stale-<s>`,
  `set-show-stale`, `set-history-<min>`, `set-six-auto|always|never`,
  `set-group`, `unhide-all`, `clear-labels`, `settings-support`, `about`;
* left panel: `support`, `advice-<band>-<i>`; status bar: `notes`,
  `toggle-left`, `toggle-table`, `toggle-history`, `toggle-advice`;
  history: `history` (the graph), `history-close`, `history-window-<i>`,
  `history:<BSSID>` (legend entries);
* table: `col-<column key>` (headers), `col-menu-group`,
  `col-menu-<column key>` (the header menu), `group-<line>`;
* the access point menu (while open): `menu-copy` (`menu-copy-ssid`,
  `menu-copy-bssid`, `menu-copy-row`), `menu-pin` / `menu-unpin`,
  `menu-label`, `menu-hide`;
* status screens: `open-location`, `retry`, `consent-learn`;
* dialogs: `ok` / `cancel` (confirmation), `label-save`, `label-cancel`,
  `label-text`, `about-close`, `about-link`, and in the Support dialog
  `jar`, `copy-usdt`, `copy-btc`, `donate-page`, `close`.

The ring's `@ap:` points cost a few hit tests each, so the ring finds
them only in scripted runs (`harness::probes_enabled`) and keeps them
until the hills or the table's hover change.
Menus and popups record theirs through `harness::probe`, so a probe exists
only while its menu is open. A probe resolves against the last frame's
layout; a modal's first frame is a sizing pass, so wait a frame or two
after opening one before aiming at its buttons.

The log has the demo state, `live`, the monitor (running, status, paused,
snapshots, seq, from the cache, interfaces, notes, serial), the counts
(rows, visible, networks, access points, stale, hidden, per band), the
history size, the advice (best channel and reason per band), the table
order (BSSIDs), the selected, hovered and connected access point, the
filter, the settings, the probes, frame times, the `idle` window, window,
ring stats and rect, font, toasts, the "clipboard", the last export,
whether the link / Settings page were "opened", the dialogs and the
harness errors.

### Taking screenshots

1. Find the Windows temp folder (`cmd.exe /c echo %TEMP%`) and create
   `%TEMP%\airring-dev\shots`.
2. Write a script there; every path in it (`shot`, `log`, `export`) must be
   an **absolute Windows path**. End it with `quit`.
3. Run it from WSL with `--demo`:

   ```bash
   AIRRING_WIN_FIXED=1 cargo run --release --target x86_64-pc-windows-gnu -p airring -- \
     --demo --script-file 'C:\Users\<you>\AppData\Local\Temp\airring-dev\shots\m2.txt'
   ```

4. Copy the PNGs to the repo's git-ignored `shots/` and look at them;
   check the `log` dump for `errors` and `toasts`.

```text
size 1360 840
theme light
lang en
wait-snapshot 2 20
move 700 830
wait 1
shot C:\Users\<you>\AppData\Local\Temp\airring-dev\shots\m2\01-main-en-light.png
click right @ap:0
move @btn:menu-copy
wait 0.6
shot C:\Users\<you>\AppData\Local\Temp\airring-dev\shots\m2\04-context-menu.png
key Escape
key Escape
sim consent-denied
wait 2.5
shot C:\Users\<you>\AppData\Local\Temp\airring-dev\shots\m2\07-consent.png
log C:\Users\<you>\AppData\Local\Temp\airring-dev\shots\m2\a.json
quit
```

### Live check (M2 gate)

On the measurement PC (one adapter, not connected, consent granted),
`--live` with `wait-snapshot 2 30; log; idle 5; log; pause on; idle 5;
log; quit` (about 17 s): 3 snapshots, none from the cache, no notes; 7
networks / 7 access points (5 on 2.4 GHz, 2 on 5 GHz), the same count and
channel set as `airring-cli --json` and `netsh wlan show networks
mode=bssid`; frame CPU p50 0.35 ms, p95 0.58 ms; while running, 26 frames
and 62 ms of CPU in 5 s (one snapshot and its 0.25 s ease, the status
bar's seconds tick); paused, 1 frame and 0 ms in 5 s. No errors, no
toasts.

### Live check (M3 gate)

Same PC and adapter (not connected), the release build, `--live` with
`wait-snapshot 2 30; log; idle 5; log; wait-snapshot 4 30; log; pause on;
wait 1; idle 5; log; quit` (about 20 s): 4 snapshots, none from the
cache, no notes, no errors, no toasts; 7 networks / 7 access points (4 on
2.4 GHz, 3 on 5 GHz; netsh lists 7 as well), so the ring shows the 2.4 and
5 GHz sectors only (outer radius 230 pt at 1360 × 840, 7 hills); 24
history samples in 7 series. Frame CPU p50 0.35 ms, p95 0.58 ms. Running,
36 frames and 78 ms of CPU in 5 s (a snapshot with its eases, the layout
move, the scan pulse and the graph's slide); paused, 1 frame and one
15.6 ms timer tick in 5 s. `airring-cli --advice --json` once: verdict
`not_connected`; 2.4 GHz 5 candidates at 20 MHz (2 of the 1/5/9/13 plan,
1 for limited clients), 5 GHz 5 candidates at 80 MHz (4 DFS), no 6 GHz.

### Live check (M4 gate)

Same PC and adapter (not connected), the 0.1.0 release build, the M3
script (about 20 s), run twice: 4 snapshots, none from the cache, no
notes, no errors, no toasts; 7 networks / 7 access points (4 on 2.4 GHz,
3 on 5 GHz, none hidden), so the ring shows the 2.4 GHz (122°) and 5 GHz
(226°) sectors only, outer radius 230 pt at 1360 × 840; 24 history
samples in 7 series. Advice: in both bands the best channel is one that
nobody is heard on (verdict `not_connected`). Frame CPU p50 0.26 ms, p95 0.52 ms while scanning.
Running, 36 frames and 109 ms of CPU in 5 s without a snapshot in the
window, 76 frames and 141 ms with one (its eases and the graph's slide);
paused, 1 frame and 0 ms in 5 s. `airring-cli` once each as a table,
`--json` and `--csv`: exit 0, 5 access points from one scan (3 on
2.4 GHz, 2 on 5 GHz), nothing on stderr; `--advice --json`: verdict
`not_connected`, 2.4 GHz 5 candidates at 20 MHz (1 for limited
clients), 5 GHz 5 candidates at 80 MHz (4 DFS), the first in each band
`free`. Closed pipe: the one-shot table
into `head -n 1` exits 0; `--watch 2` (table, `--json`, `--csv`) with
the reader closing after the first line exits 0 at its next write, on
Windows natively, with no process left. (Through WSL interop the
Linux-side relay of the exe gets the SIGPIPE instead, so `winrun.sh`
reports 141 there.)

## Defender scan (M4)

SPEC.md §3 M4: a local Microsoft Defender custom scan of the 0.1.0
release builds (`cargo build --release --locked --target
x86_64-pc-windows-gnu`, the profile CI and release.yml use) on the
author's PC, run as `MpCmdRun.exe -Scan -ScanType 3 -File <exe>
-DisableRemediation` from a copy in `%TEMP%\airring-dev\defender`. Local
scan only: no sample submission, no upload.

| exe | size | result |
|---|---|---|
| `airring.exe` (published as `AirRing.exe`) | 15.2 MiB | no threats found, exit 0 |
| `airring-cli.exe` | 1.9 MiB | no threats found, exit 0 |

Defender platform 4.18.26100.4, signatures 1.463.604.0 (updated the
same day), real-time protection on; `Get-MpThreatDetection` listed
nothing for either file. Both exes import only system DLLs
(`scripts/check-exe-imports.sh`). This says nothing about SmartScreen
reputation or other vendors' engines; the README's FAQ covers those.

## Architecture

| Module | Role |
|---|---|
| `main.rs` | arguments, `--cli` routing, panic note, window options |
| `app/` | state and frame loop (`mod.rs`), the scan loop (`monitor.rs`), actions (`apply.rs`), ring and history glue, harness glue, headless frame tests |
| `model.rs` | `AirView`: the airspace from the engine's events; filter, sort, grouping, counts |
| `ring/` | the channel ring: `layout`, `geometry`, `mesh`, `labels`, `paint`, `tooltip` |
| `ap_table.rs` | the access point table |
| `history_view.rs`, `advice_view.rs` | the signal history graph and the channel advice card |
| `panels.rs` | toolbar, settings popup, left panel, status bar, status screens, About |
| `actions.rs` | `Action` and the shared access point menu |
| `dialogs.rs` | confirmation, label dialog, toasts |
| `support.rs` | the Support dialog (Monobank jar, USDT TRC-20, BTC, QR codes) |
| `settings.rs` | persisted settings, versioned `migrate` / `sanitize` |
| `i18n.rs` | every string in English and Ukrainian (`Strings`), plurals and number formats (`Tr`) |
| `colors.rs` | OKLCH, the 16-hue SSID palette (FNV-1a of the raw SSID), band, security and generation colors |
| `theme.rs`, `widgets.rs` | the Windows 11 look and small widgets |
| `harness.rs` | the script parser and input injection |
| `platform.rs` | links (https allowlist), the location settings page, the save dialog, local time, the shell thread |
| `console.rs`, `icon_art.rs` | the `--cli` console, the app icon |

`jobs.rs` of LanRing (a background query slot) has no counterpart: the
scan loop's events arrive through `app/monitor.rs`, and the save dialog
uses a one-shot channel.
