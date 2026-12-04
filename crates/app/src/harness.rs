//! UI test harness: `airring.exe --demo --script "cmd; cmd; ..."` (from
//! RingScan via LanRing).
//!
//! The script drives the real app through egui's input pipeline, so tests
//! exercise exactly what a user would: [`Harness::drive`] runs in
//! `App::raw_input_hook` before every frame, removes the OS's own mouse,
//! keyboard and focus events (the window may pop up under the user's
//! cursor) and injects the scripted ones instead. Commands that are not
//! input (screenshots, settings, state dumps) are handed to the app as
//! [`AppCmd`]s, which it applies at the start of the same frame. The app
//! keeps repainting continuously while a script runs, except in an `idle`
//! window: there it must rest on its own, and the harness only wakes up
//! when the window ends (the log's `idle.frames` counts the frames drawn
//! in between).
//!
//! Coordinates are egui points (pixels at 100 % scaling). A pointer target
//! can also be `@name`, a probe point the app publishes every frame:
//! `@ap:<BSSID>` and `@ap:<n>` (an access point on the ring; `n` is its
//! row in the table's order), `@center` (the ring's center), `@row:<BSSID>`
//! and `@row:<n>` (a table row, when visible), and `@btn:<name>` (buttons, menu entries and settings: the list is in the
//! crate's README). Menus and popups record their probes through [`probe`]
//! from anywhere in the UI. A probe resolves against the last frame's
//! layout; a pointer command right after an app command of the same frame
//! (filter, band, ...) waits one frame for the new layout.
//!
//! | command | effect |
//! |---|---|
//! | `wait <sec>` | let frames run |
//! | `wait-snapshot [n] [timeout]` | until the app has applied `n` snapshots in total (default 1; timeout 30 s) |
//! | `size <w> <h>` | resize the window's inner area |
//! | `move <x> <y>` / `move @probe` | move the pointer |
//! | `click [left\|right\|middle] <x> <y>\|@probe [left\|right\|middle]` | press + release |
//! | `dblclick <x> <y>\|@probe` | double click |
//! | `scroll <dy>` | mouse wheel, points (positive = up) |
//! | `key <Name> [ctrl] [shift] [alt]` | egui key name (`Escape`, `F5`, `Space`, `ArrowDown`, `C`, ...) |
//! | `type <text>` | text input |
//! | `shot <file.png>` | screenshot of the app's window (waits until written) |
//! | `lang uk\|en\|auto`, `theme light\|dark\|system` | settings |
//! | `color ssid\|security\|generation` | the color mode |
//! | `band all\|2.4\|5\|6` | the band chips |
//! | `filter <text>` | the search box (no text = clear) |
//! | `select <BSSID>\|<n>\|none` | select an access point (`n`: row in the table's order) |
//! | `pause [on\|off]` | pause or resume (no argument: toggle) |
//! | `scan` | Scan now |
//! | `pin <BSSID>\|<n>`, `unpin <BSSID>\|<n>` | pin to (unpin from) the history graph |
//! | `label <BSSID>\|<n> [text]` | set (no text: remove) a label |
//! | `hide <BSSID>\|<n>`, `unhide-all` | hide an access point, show all again |
//! | `export <file.csv\|file.json>` | export without the save dialog (a bare name goes to `%TEMP%\airring-dev`) |
//! | `panel left\|table\|history\|advice on\|off` | show or hide a panel |
//! | `set <key> <value>` | `interval <s>`, `history <min>`, `stale <s>`, `show-stale on\|off`, `six auto\|always\|never`, `group on\|off`, `pause-on-start on\|off`, `column <name> on\|off`, `sort <column> [asc\|desc]` |
//! | `sim normal\|consent-denied\|no-adapter\|gone\|crowded\|no-6ghz` | restart the simulated monitor in that state (`--demo` only) |
//! | `log <file.json>` | dump state as JSON |
//! | `idle <sec>` | stop driving frames for `sec` seconds (see above) |
//! | `quit` | close the window |
//!
//! A script that is still running after [`MAX_RUNTIME`] quits on its own.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eframe::egui::{
    Context, Event, Id, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2,
    RawInput, Rect, TouchPhase, Vec2, pos2, vec2,
};

/// Probe rects recorded through [`probe`] this frame.
#[derive(Clone, Default)]
struct UiProbes {
    on: bool,
    list: Vec<(String, Rect)>,
}

fn ui_probes_id() -> Id {
    Id::unique("airring-harness-probes")
}

/// Turns [`probe`] on for this context (the app does it when a script
/// runs; otherwise recording costs nothing).
pub fn enable_probes(ctx: &Context) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<UiProbes>(ui_probes_id()).on = true);
}

/// Whether [`enable_probes`] was called for this context (views skip
/// probe work that costs more than a push otherwise).
pub fn probes_enabled(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<UiProbes>(ui_probes_id()).on)
}

/// Records the rect of an interactive element as `@btn:<name>` from
/// anywhere in the UI, including menus and popups that the app's own probe
/// lists do not reach. A no-op unless [`enable_probes`] was called.
pub fn probe(ctx: &Context, name: &str, rect: Rect) {
    ctx.data_mut(|d| {
        let p = d.get_temp_mut_or_default::<UiProbes>(ui_probes_id());
        if p.on {
            p.list.push((name.to_string(), rect));
        }
    });
}

/// The probes [`probe`] recorded since the last call (the app takes them
/// once per frame, after the UI ran).
pub fn take_probes(ctx: &Context) -> Vec<(String, Rect)> {
    ctx.data_mut(|d| {
        std::mem::take(&mut d.get_temp_mut_or_default::<UiProbes>(ui_probes_id()).list)
    })
}

/// Safety net: a script never runs longer than this (seconds).
pub const MAX_RUNTIME: f64 = 600.0;
/// A screenshot that does not arrive within this time (minimized window)
/// is reported in the log and skipped.
const SHOT_TIMEOUT: f64 = 10.0;

/// Where a pointer command goes.
#[derive(Clone, Debug, PartialEq)]
pub enum At {
    Point(Pos2),
    /// A named probe point published by the app (see the module docs).
    Probe(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Wait(f64),
    /// `wait-snapshot [n] [timeout]`.
    WaitSnapshot(u64, f64),
    Move(At),
    Click(At, PointerButton),
    DblClick(At),
    Scroll(f32),
    Key(Key, Modifiers),
    Type(String),
    Shot(PathBuf),
    /// `idle <sec>`: stop driving frames for a while (see the module docs).
    Idle(f64),
    /// A command for the app; `true` = it ends the frame (one per frame,
    /// like the clicks it stands for).
    App(AppCmd, bool),
    Quit,
}

/// Which access point a command names: a BSSID, or a row in the table's
/// order.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Bssid(airring_core::Mac),
    Row(usize),
}

impl Target {
    fn parse(s: &str) -> Result<Target, String> {
        let s = s.trim();
        if let Ok(n) = s.parse::<usize>() {
            return Ok(Target::Row(n));
        }
        s.parse()
            .map(Target::Bssid)
            .map_err(|_| format!("not a BSSID or row number: {s}"))
    }
}

/// Non-input commands, applied by the app.
#[derive(Clone, Debug, PartialEq)]
pub enum AppCmd {
    Resize(Vec2),
    Shot(PathBuf),
    Lang(String),
    Theme(String),
    Color(crate::settings::ColorMode),
    Band(crate::settings::BandFilter),
    Filter(String),
    Select(Option<Target>),
    /// `None` = toggle.
    Pause(Option<bool>),
    Scan,
    Pin(Target, bool),
    Label(Target, Option<String>),
    Hide(Target),
    UnhideAll,
    Export(PathBuf),
    Panel(String, bool),
    Set(String, String),
    /// `sim <state>`: restart the simulated monitor.
    Sim(String),
    Log(PathBuf),
    /// An `idle` window starts (the app notes its frame count).
    IdleStart,
    /// The `idle` window of this many seconds ended.
    IdleEnd(f64),
    Quit,
}

/// Resolves a probe name to a screen point (see [`Harness::resolver`]).
pub type Resolver = Box<dyn Fn(&str) -> Option<Pos2>>;

pub struct Harness {
    cmds: Vec<Cmd>,
    idx: usize,
    /// Sub-step of a multi-frame command (click = press, release).
    step: u32,
    wait_until: Option<f64>,
    /// Screenshots requested but not yet written.
    pub shots_pending: Arc<AtomicUsize>,
    awaiting_shots: bool,
    shot_wait_since: Option<f64>,
    out: Vec<AppCmd>,
    started: Option<f64>,
    pub errors: Vec<String>,
    pub pointer: Option<Pos2>,
    /// Probe points of the last frame, set by the app.
    pub probes: HashMap<String, Pos2>,
    /// Resolves probes that are not in `probes` (`@host:<ip>`,
    /// `@slot:<n>`, `@block:<n>`: computed from the ring's geometry of
    /// the last frame), set by the app.
    pub resolver: Option<Resolver>,
    /// The end of the running `idle` window (frame time).
    idle_until: Option<f64>,
}

fn parse_f32(s: Option<&str>, what: &str) -> Result<f32, String> {
    s.ok_or_else(|| format!("missing {what}"))?
        .parse::<f32>()
        .map_err(|e| format!("bad {what}: {e}"))
}

fn key_by_name(name: &str) -> Option<Key> {
    let alias = match name.to_ascii_lowercase().as_str() {
        "esc" => "Escape",
        "del" => "Delete",
        "left" => "ArrowLeft",
        "right" => "ArrowRight",
        "up" => "ArrowUp",
        "down" => "ArrowDown",
        "return" => "Enter",
        _ => name,
    };
    Key::from_name(alias).or_else(|| {
        // Single letters are case-insensitive.
        let up = alias.to_ascii_uppercase();
        Key::from_name(&up)
    })
}

/// Parses a pointer target (`x y` or `@probe`) from the start of `tokens`;
/// returns it and the number of tokens used.
fn parse_at(tokens: &[&str]) -> Result<(At, usize), String> {
    match tokens.first() {
        Some(t) if t.starts_with('@') && t.len() > 1 => Ok((At::Probe(t[1..].to_string()), 1)),
        _ => {
            let x = parse_f32(tokens.first().copied(), "x")?;
            let y = parse_f32(tokens.get(1).copied(), "y")?;
            Ok((At::Point(pos2(x, y)), 2))
        }
    }
}

/// `on` / `off` (and synonyms).
fn parse_on(v: &str) -> Result<bool, String> {
    match v.trim().to_ascii_lowercase().as_str() {
        "on" | "show" | "true" | "1" | "yes" => Ok(true),
        "off" | "hide" | "false" | "0" | "no" => Ok(false),
        other => Err(format!("on or off, not {other}")),
    }
}

/// Parses one command; `rest` is the text after the command name.
fn parse_cmd(line: &str) -> Result<Cmd, String> {
    let line = line.trim();
    let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let mut args = rest.split_whitespace();
    let mut f = |what: &str| parse_f32(args.next(), what);
    let app = |c: AppCmd| Cmd::App(c, false);
    let app1 = |c: AppCmd| Cmd::App(c, true);
    Ok(match name.to_ascii_lowercase().as_str() {
        "wait" => Cmd::Wait(f64::from(f("seconds")?)),
        "wait-snapshot" => {
            let n = match tokens.first() {
                Some(t) => t
                    .parse::<u64>()
                    .map_err(|e| format!("bad count {t}: {e}"))?,
                None => 1,
            };
            let t = match tokens.get(1) {
                Some(t) => t
                    .parse::<f64>()
                    .map_err(|e| format!("bad timeout {t}: {e}"))?,
                None => 30.0,
            };
            if !(0.0..=MAX_RUNTIME).contains(&t) {
                return Err(format!(
                    "wait-snapshot: timeout {t} is not within 0..{MAX_RUNTIME}"
                ));
            }
            Cmd::WaitSnapshot(n, t)
        }
        "size" => app(AppCmd::Resize(vec2(f("width")?, f("height")?))),
        "move" => Cmd::Move(parse_at(&tokens)?.0),
        "click" => {
            // The button may come first or last: `click right @x`,
            // `click @x right`, `click 10 20 middle`.
            let button_name = |t: &str| matches!(t, "left" | "right" | "middle");
            let (tokens, first) = match tokens.split_first() {
                Some((b, rest)) if button_name(b) => (rest, Some(*b)),
                _ => (&tokens[..], None),
            };
            let (p, used) = parse_at(tokens)?;
            let button = match first.or(tokens.get(used).copied()).unwrap_or("left") {
                "left" => PointerButton::Primary,
                "right" => PointerButton::Secondary,
                "middle" => PointerButton::Middle,
                b => return Err(format!("unknown button {b}")),
            };
            Cmd::Click(p, button)
        }
        "dblclick" => Cmd::DblClick(parse_at(&tokens)?.0),
        "scroll" => Cmd::Scroll(f("dy")?),
        "key" => {
            let mut it = rest.split_whitespace();
            let kname = it.next().ok_or("missing key name")?;
            let key = key_by_name(kname).ok_or_else(|| format!("unknown key {kname}"))?;
            let mut m = Modifiers::NONE;
            for modifier in it {
                match modifier.to_ascii_lowercase().as_str() {
                    "ctrl" => {
                        m.ctrl = true;
                        m.command = true;
                    }
                    "shift" => m.shift = true,
                    "alt" => m.alt = true,
                    other => return Err(format!("unknown modifier {other}")),
                }
            }
            Cmd::Key(key, m)
        }
        "type" => Cmd::Type(rest.to_string()),
        "shot" if !rest.is_empty() => Cmd::Shot(PathBuf::from(rest)),
        "lang" if matches!(rest, "uk" | "en" | "auto") => app(AppCmd::Lang(rest.into())),
        "theme" if matches!(rest, "light" | "dark" | "system") => app(AppCmd::Theme(rest.into())),
        "color" | "colors" => app(AppCmd::Color(
            crate::settings::ColorMode::from_key(&rest.to_ascii_lowercase())
                .ok_or_else(|| format!("color: ssid, security or generation, not {rest}"))?,
        )),
        "band" => app(AppCmd::Band(
            crate::settings::BandFilter::from_key(rest)
                .ok_or_else(|| format!("band: all, 2.4, 5 or 6, not {rest}"))?,
        )),
        "filter" => app(AppCmd::Filter(rest.to_string())),
        "select" if rest.eq_ignore_ascii_case("none") => app1(AppCmd::Select(None)),
        "select" if !rest.is_empty() => app1(AppCmd::Select(Some(Target::parse(rest)?))),
        "pause" if rest.is_empty() => app1(AppCmd::Pause(None)),
        "pause" => app1(AppCmd::Pause(Some(parse_on(rest)?))),
        "resume" => app1(AppCmd::Pause(Some(false))),
        "scan" => app1(AppCmd::Scan),
        "pin" if !rest.is_empty() => app1(AppCmd::Pin(Target::parse(rest)?, true)),
        "unpin" if !rest.is_empty() => app1(AppCmd::Pin(Target::parse(rest)?, false)),
        "label" if !rest.is_empty() => {
            let (t, text) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let text = text.trim();
            app1(AppCmd::Label(
                Target::parse(t)?,
                (!text.is_empty()).then(|| text.to_string()),
            ))
        }
        "hide" if !rest.is_empty() => app1(AppCmd::Hide(Target::parse(rest)?)),
        "unhide-all" => app1(AppCmd::UnhideAll),
        "export" if !rest.is_empty() => app1(AppCmd::Export(PathBuf::from(rest))),
        "panel" => {
            let (which, state) = rest
                .split_once(char::is_whitespace)
                .ok_or("panel needs left|table|history|advice and on|off")?;
            let which = which.to_ascii_lowercase();
            if !matches!(which.as_str(), "left" | "table" | "history" | "advice") {
                return Err(format!("unknown panel {which}"));
            }
            app(AppCmd::Panel(
                which,
                parse_on(state).map_err(|e| format!("panel: {e}"))?,
            ))
        }
        "set" => {
            let (k, v) = rest
                .split_once(char::is_whitespace)
                .ok_or("set needs a key and a value")?;
            app(AppCmd::Set(k.to_ascii_lowercase(), v.trim().to_string()))
        }
        "sim"
            if matches!(
                rest,
                "normal" | "consent-denied" | "no-adapter" | "gone" | "crowded" | "no-6ghz"
            ) =>
        {
            app1(AppCmd::Sim(rest.to_string()))
        }
        "log" if !rest.is_empty() => app1(AppCmd::Log(PathBuf::from(rest))),
        "idle" => {
            // Finite and within a script's lifetime (the window's wake-up
            // is a `Duration`, which an infinite or negative time is not).
            let s = f("seconds")?;
            if !(0.0..=MAX_RUNTIME as f32).contains(&s) {
                return Err(format!("idle: {s} s is not within 0..{MAX_RUNTIME}"));
            }
            Cmd::Idle(f64::from(s))
        }
        "quit" | "exit" => Cmd::Quit,
        _ => return Err(format!("unknown command: {line}")),
    })
}

/// Real user input that the harness replaces with scripted input.
fn is_user_input(e: &Event) -> bool {
    matches!(
        e,
        Event::PointerMoved(_)
            | Event::MouseMoved(_)
            | Event::PointerButton { .. }
            | Event::PointerGone
            | Event::MouseWheel { .. }
            | Event::Key { .. }
            | Event::Text(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::ModifiersChanged(_)
            | Event::WindowFocused(_)
            | Event::Zoom(_)
            | Event::Touch { .. }
    )
}

impl Harness {
    pub fn parse(script: &str) -> Result<Harness, String> {
        let cmds = script
            .split([';', '\n'])
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| parse_cmd(l).map_err(|e| format!("{e} (in `{l}`)")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Harness {
            cmds,
            idx: 0,
            step: 0,
            wait_until: None,
            shots_pending: Arc::new(AtomicUsize::new(0)),
            awaiting_shots: false,
            shot_wait_since: None,
            out: Vec::new(),
            started: None,
            errors: Vec::new(),
            pointer: None,
            probes: HashMap::new(),
            resolver: None,
            idle_until: None,
        })
    }

    pub fn finished(&self) -> bool {
        self.idx >= self.cmds.len()
    }

    /// Seconds left of a running `idle` window (`now` on the app's clock,
    /// the one [`Self::drive`] gets), or `None` when the harness drives
    /// every frame.
    pub fn idle_left(&self, now: f64) -> Option<f64> {
        self.idle_until.map(|u| (u - now).max(0.0))
    }

    /// Commands for the app, collected by [`Self::drive`] this frame.
    pub fn take_app_cmds(&mut self) -> Vec<AppCmd> {
        std::mem::take(&mut self.out)
    }

    /// Screen point of a pointer target. A probe is resolved once per
    /// command (when its first step runs) and then kept, so a multi-frame
    /// click stays where it started even if the chart moves.
    fn resolve(&mut self, at: &At) -> Option<Pos2> {
        match at {
            At::Point(p) => Some(*p),
            At::Probe(_) if self.step > 0 => self.pointer,
            At::Probe(name) => {
                let p = self
                    .probes
                    .get(name)
                    .copied()
                    .or_else(|| self.resolver.as_ref().and_then(|f| f(name)));
                if p.is_none() {
                    self.errors.push(format!("probe @{name} not available"));
                }
                p
            }
        }
    }

    fn next(&mut self) {
        self.idx += 1;
        self.step = 0;
        self.wait_until = None;
    }

    /// Replaces the frame's user input with scripted input. Call once per
    /// frame from `raw_input_hook`; `now` is the frame time in seconds.
    pub fn drive(&mut self, raw: &mut RawInput, now: f64, snapshots: u64) {
        raw.events.retain(|e| !is_user_input(e));
        raw.focused = true;
        let started = *self.started.get_or_insert(now);
        if now - started > MAX_RUNTIME && !self.finished() {
            self.errors.push(format!("script exceeded {MAX_RUNTIME} s"));
            self.out.push(AppCmd::Quit);
            self.idx = self.cmds.len();
            return;
        }
        if self.awaiting_shots {
            let since = *self.shot_wait_since.get_or_insert(now);
            if self.shots_pending.load(Ordering::Acquire) > 0 && now - since < SHOT_TIMEOUT {
                return;
            }
            if now - since >= SHOT_TIMEOUT {
                self.errors
                    .push(format!("screenshot not delivered within {SHOT_TIMEOUT} s"));
            }
            self.awaiting_shots = false;
            self.shot_wait_since = None;
        }
        // Run commands until one needs to wait for the next frame.
        let queued = self.out.len();
        while let Some(cmd) = self.cmds.get(self.idx).cloned() {
            // A probe resolves against the last frame's layout: after an
            // app command of this frame (filter, chip, select, ...) that
            // layout is stale, so the pointer command waits one frame.
            if self.out.len() > queued
                && self.step == 0
                && matches!(
                    &cmd,
                    Cmd::Move(At::Probe(_))
                        | Cmd::Click(At::Probe(_), _)
                        | Cmd::DblClick(At::Probe(_))
                )
            {
                return;
            }
            match cmd {
                Cmd::Wait(s) => {
                    let until = *self.wait_until.get_or_insert(now + s);
                    if now < until {
                        return;
                    }
                    self.next();
                }
                Cmd::Idle(s) => match self.idle_until {
                    None => {
                        self.idle_until = Some(now + s);
                        self.out.push(AppCmd::IdleStart);
                        return;
                    }
                    Some(until) if now < until => return,
                    Some(_) => {
                        self.idle_until = None;
                        self.out.push(AppCmd::IdleEnd(s));
                        self.next();
                        return;
                    }
                },
                Cmd::WaitSnapshot(n, t) => {
                    let until = *self.wait_until.get_or_insert(now + t);
                    if snapshots < n && now < until {
                        return;
                    }
                    if snapshots < n {
                        self.errors
                            .push(format!("wait-snapshot: {snapshots} of {n} within {t} s"));
                    }
                    self.next();
                }
                Cmd::Move(at) => {
                    let Some(p) = self.resolve(&at) else {
                        self.next();
                        continue;
                    };
                    raw.events.push(Event::PointerMoved(p));
                    self.pointer = Some(p);
                    self.next();
                    return;
                }
                Cmd::Click(at, button) => {
                    let Some(p) = self.resolve(&at) else {
                        self.next();
                        continue;
                    };
                    let pressed = self.step == 0;
                    if pressed {
                        raw.events.push(Event::PointerMoved(p));
                        self.pointer = Some(p);
                    }
                    raw.events.push(Event::PointerButton {
                        pos: p,
                        button,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                    if pressed {
                        self.step = 1;
                    } else {
                        self.next();
                    }
                    return;
                }
                Cmd::DblClick(at) => {
                    let Some(p) = self.resolve(&at) else {
                        self.next();
                        continue;
                    };
                    if self.step == 0 {
                        raw.events.push(Event::PointerMoved(p));
                        self.pointer = Some(p);
                    }
                    raw.events.push(Event::PointerButton {
                        pos: p,
                        button: PointerButton::Primary,
                        pressed: self.step.is_multiple_of(2),
                        modifiers: Modifiers::NONE,
                    });
                    self.step += 1;
                    if self.step == 4 {
                        self.next();
                    }
                    return;
                }
                Cmd::Scroll(dy) => {
                    raw.events.push(Event::MouseWheel {
                        unit: MouseWheelUnit::Point,
                        delta: vec2(0.0, dy),
                        phase: TouchPhase::Move,
                        source: MouseWheelSource::Wheel,
                        modifiers: Modifiers::NONE,
                    });
                    self.next();
                    return;
                }
                Cmd::Key(key, m) => {
                    let pressed = self.step == 0;
                    if pressed && m != Modifiers::NONE {
                        raw.events.push(Event::ModifiersChanged(m));
                    }
                    // winit turns Ctrl+C/X into clipboard events; mirror it.
                    if pressed && m.command && !m.shift && !m.alt {
                        match key {
                            Key::C => raw.events.push(Event::Copy),
                            Key::X => raw.events.push(Event::Cut),
                            _ => {}
                        }
                    }
                    raw.events.push(Event::Key {
                        key,
                        physical_key: Some(key),
                        pressed,
                        repeat: false,
                        modifiers: m,
                    });
                    if pressed {
                        self.step = 1;
                    } else {
                        if m != Modifiers::NONE {
                            raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
                        }
                        self.next();
                    }
                    return;
                }
                Cmd::Type(text) => {
                    raw.events.push(Event::Text(text));
                    self.next();
                    return;
                }
                Cmd::Shot(p) => {
                    self.shots_pending.fetch_add(1, Ordering::AcqRel);
                    self.out.push(AppCmd::Shot(p));
                    self.awaiting_shots = true;
                    self.next();
                    return;
                }
                Cmd::App(c, ends_frame) => {
                    self.out.push(c);
                    self.next();
                    if ends_frame {
                        return;
                    }
                }
                Cmd::Quit => {
                    self.out.push(AppCmd::Quit);
                    self.idx = self.cmds.len();
                    return;
                }
            }
        }
    }
}

/// Saves a screenshot as PNG (RGBA8). Runs on the caller's thread.
pub fn save_png(path: &std::path::Path, img: &eframe::egui::ColorImage) -> std::io::Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        std::fs::create_dir_all(dir)?;
    }
    let file = std::fs::File::create(path)?;
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, img.size[0] as u32, img.size[1] as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    let mut writer = enc.write_header().map_err(std::io::Error::other)?;
    let mut data = Vec::with_capacity(img.pixels.len() * 4);
    for px in &img.pixels {
        // Screenshots are opaque; unmultiply defensively anyway.
        let [r, g, b, a] = px.to_srgba_unmultiplied();
        data.extend_from_slice(&[r, g, b, a]);
    }
    writer
        .write_image_data(&data)
        .map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{BandFilter, ColorMode};

    fn mac(s: &str) -> airring_core::Mac {
        s.parse().unwrap()
    }

    #[test]
    fn parses_idle_and_waits() {
        let h = Harness::parse("idle 2.5; wait-snapshot; wait-snapshot 3 10").unwrap();
        assert_eq!(h.cmds[0], Cmd::Idle(2.5));
        assert_eq!(h.cmds[1], Cmd::WaitSnapshot(1, 30.0));
        assert_eq!(h.cmds[2], Cmd::WaitSnapshot(3, 10.0));
        // An idle time that is not a duration is a parse error, not a
        // panic when the window's wake-up is scheduled.
        for bad in [
            "idle inf",
            "idle NaN",
            "idle -1",
            "idle 1e39",
            "idle 100000",
            "idle",
            "wait-snapshot x",
            "wait-snapshot 1 inf",
            "wait-snapshot 1 -2",
        ] {
            assert!(Harness::parse(bad).is_err(), "{bad}");
        }
    }

    /// `idle` stops the continuous repaint for its window, then reports.
    #[test]
    fn idle_window_starts_and_ends() {
        let mut h = Harness::parse("idle 2; quit").unwrap();
        let mut raw = RawInput::default();
        h.drive(&mut raw, 10.0, 0);
        assert_eq!(h.take_app_cmds(), vec![AppCmd::IdleStart]);
        assert_eq!(h.idle_left(10.5), Some(1.5));
        h.drive(&mut raw, 11.0, 0);
        assert!(h.take_app_cmds().is_empty());
        h.drive(&mut raw, 12.1, 0);
        assert_eq!(h.take_app_cmds(), vec![AppCmd::IdleEnd(2.0)]);
        assert_eq!(h.idle_left(12.1), None);
        h.drive(&mut raw, 12.2, 0);
        assert_eq!(h.take_app_cmds(), vec![AppCmd::Quit]);
    }

    /// `wait-snapshot` waits for the app's snapshot count, then goes on (a
    /// timeout is reported, not fatal).
    #[test]
    fn wait_snapshot_follows_the_count() {
        let mut h = Harness::parse("wait-snapshot 2 5; quit").unwrap();
        let mut raw = RawInput::default();
        h.drive(&mut raw, 0.0, 0);
        h.drive(&mut raw, 1.0, 1);
        assert!(h.take_app_cmds().is_empty());
        h.drive(&mut raw, 2.0, 2);
        assert_eq!(h.take_app_cmds(), vec![AppCmd::Quit]);
        assert!(h.errors.is_empty());
        let mut h = Harness::parse("wait-snapshot 2 1; quit").unwrap();
        h.drive(&mut raw, 0.0, 0);
        h.drive(&mut raw, 1.5, 0);
        assert_eq!(h.take_app_cmds(), vec![AppCmd::Quit]);
        assert_eq!(h.errors.len(), 1);
    }

    #[test]
    fn parses_commands() {
        let h = Harness::parse(
            "wait 1.5; size 1024 700; click 10 20 right; key F5; key c ctrl; type hello world; \
             shot C:\\tmp\\a b.png; scan; pause; pause off; resume; quit",
        )
        .unwrap();
        assert_eq!(h.cmds.len(), 12);
        assert_eq!(
            h.cmds[1],
            Cmd::App(AppCmd::Resize(vec2(1024.0, 700.0)), false)
        );
        assert_eq!(
            h.cmds[2],
            Cmd::Click(At::Point(pos2(10.0, 20.0)), PointerButton::Secondary)
        );
        assert_eq!(h.cmds[5], Cmd::Type("hello world".into()));
        assert_eq!(h.cmds[6], Cmd::Shot(PathBuf::from("C:\\tmp\\a b.png")));
        assert_eq!(h.cmds[7], Cmd::App(AppCmd::Scan, true));
        assert_eq!(h.cmds[8], Cmd::App(AppCmd::Pause(None), true));
        assert_eq!(h.cmds[9], Cmd::App(AppCmd::Pause(Some(false)), true));
        assert_eq!(h.cmds[10], Cmd::App(AppCmd::Pause(Some(false)), true));
        let h = Harness::parse(
            "click @ap:02:11:22:33:44:55 right; move @row:3; dblclick @btn:ok; click @center",
        )
        .unwrap();
        assert_eq!(
            h.cmds[0],
            Cmd::Click(
                At::Probe("ap:02:11:22:33:44:55".into()),
                PointerButton::Secondary
            )
        );
        assert_eq!(h.cmds[1], Cmd::Move(At::Probe("row:3".into())));
        assert_eq!(h.cmds[2], Cmd::DblClick(At::Probe("btn:ok".into())));
        // The button may also come before the target.
        let h = Harness::parse("click right @row:1; click middle 5 6").unwrap();
        assert_eq!(
            h.cmds[0],
            Cmd::Click(At::Probe("row:1".into()), PointerButton::Secondary)
        );
        assert!(Harness::parse("click right").is_err());
        let h = Harness::parse(
            "select 02-11-22-33-44-55; select 4; select none; filter cafe; filter; band 2.4; \
             band all; color security; colors generation; pin 3; unpin 02:11:22:33:44:55; \
             label 2 Kitchen sink; label 2; hide 1; unhide-all; export a.csv; \
             panel table off; panel history on; set interval 10; sim consent-denied; \
             log C:\\x\\s.json",
        )
        .unwrap();
        let ap = mac("02:11:22:33:44:55");
        assert_eq!(
            h.cmds,
            vec![
                Cmd::App(AppCmd::Select(Some(Target::Bssid(ap))), true),
                Cmd::App(AppCmd::Select(Some(Target::Row(4))), true),
                Cmd::App(AppCmd::Select(None), true),
                Cmd::App(AppCmd::Filter("cafe".into()), false),
                Cmd::App(AppCmd::Filter(String::new()), false),
                Cmd::App(AppCmd::Band(BandFilter::G2_4), false),
                Cmd::App(AppCmd::Band(BandFilter::All), false),
                Cmd::App(AppCmd::Color(ColorMode::Security), false),
                Cmd::App(AppCmd::Color(ColorMode::Generation), false),
                Cmd::App(AppCmd::Pin(Target::Row(3), true), true),
                Cmd::App(AppCmd::Pin(Target::Bssid(ap), false), true),
                Cmd::App(
                    AppCmd::Label(Target::Row(2), Some("Kitchen sink".into())),
                    true
                ),
                Cmd::App(AppCmd::Label(Target::Row(2), None), true),
                Cmd::App(AppCmd::Hide(Target::Row(1)), true),
                Cmd::App(AppCmd::UnhideAll, true),
                Cmd::App(AppCmd::Export(PathBuf::from("a.csv")), true),
                Cmd::App(AppCmd::Panel("table".into(), false), false),
                Cmd::App(AppCmd::Panel("history".into(), true), false),
                Cmd::App(AppCmd::Set("interval".into(), "10".into()), false),
                Cmd::App(AppCmd::Sim("consent-denied".into()), true),
                Cmd::App(AppCmd::Log(PathBuf::from("C:\\x\\s.json")), true),
            ]
        );
        for bad in [
            "bogus 1",
            "key NoSuchKey",
            "panel middle on",
            "panel table maybe",
            "band 7",
            "color rainbow",
            "select zz:zz",
            "pin",
            "pause maybe",
            "sim chaos",
            "lang fr",
            "click 1 2 back",
            "set interval",
        ] {
            assert!(Harness::parse(bad).is_err(), "{bad}");
        }
    }

    /// Probes the app did not publish come from the resolver; unknown
    /// ones are reported and skipped.
    #[test]
    fn probes_fall_back_to_the_resolver() {
        let mut h = Harness::parse("click @ap:3; click @btn:none; quit").unwrap();
        h.resolver = Some(Box::new(|name: &str| {
            (name == "ap:3").then_some(pos2(50.0, 60.0))
        }));
        let mut raw = RawInput::default();
        h.drive(&mut raw, 0.0, 0);
        assert!(raw.events.iter().any(|e| matches!(
            e,
            Event::PointerButton { pos, pressed: true, .. } if *pos == pos2(50.0, 60.0)
        )));
        for t in 1..6 {
            let mut raw = RawInput::default();
            h.drive(&mut raw, f64::from(t) * 0.1, 0);
        }
        assert!(h.finished());
        assert_eq!(h.errors, vec!["probe @btn:none not available".to_string()]);
        assert!(h.take_app_cmds().contains(&AppCmd::Quit));
    }
}

#[cfg(test)]
mod probe_tests {
    use super::*;

    #[test]
    fn ui_probes_record_only_when_enabled() {
        let ctx = Context::default();
        let r = Rect::from_min_size(pos2(1.0, 2.0), vec2(3.0, 4.0));
        probe(&ctx, "menu-ping", r);
        assert!(take_probes(&ctx).is_empty());
        enable_probes(&ctx);
        probe(&ctx, "menu-ping", r);
        assert_eq!(take_probes(&ctx), vec![("menu-ping".to_string(), r)]);
        assert!(take_probes(&ctx).is_empty(), "taken once");
    }

    /// A probe after an app command waits for the frame that applied it.
    #[test]
    fn probes_after_an_app_command_wait_a_frame() {
        let mut h = Harness::parse("filter cafe; click @row:3").unwrap();
        h.probes.insert("row:3".into(), pos2(5.0, 5.0));
        let mut raw = RawInput::default();
        h.drive(&mut raw, 0.0, 0);
        assert_eq!(h.take_app_cmds(), vec![AppCmd::Filter("cafe".into())]);
        assert!(raw.events.is_empty(), "clicked on the old layout");
        let mut raw = RawInput::default();
        h.drive(&mut raw, 0.1, 0);
        assert!(
            raw.events
                .iter()
                .any(|e| matches!(e, Event::PointerButton { pressed: true, .. }))
        );
    }
}
