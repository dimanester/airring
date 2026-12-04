//! [`AirView`]: the GUI's state of the airspace, built from the scan
//! loop's [`Event`]s, and the filter / sort / group logic the table and the
//! ring share.
//!
//! * **Status.** `Started` sets the interfaces and the active one;
//!   `ConsentDenied`, `NoAdapter` and `AdapterGone` switch the window to
//!   their screens until the next snapshot (which means the state is
//!   over); `Paused` and `Stopped` are kept for the toolbar and the status
//!   bar.
//! * **Snapshot.** The latest [`Snapshot`] is kept whole (an `Arc`, the
//!   engine's merged set in its stable BSSID order); [`AirView::rows`] is
//!   aligned with its `bss` and adds what the table and the filter need
//!   (the lower-case search text, the BSSID as hex digits). Entries the
//!   engine still keeps as stale but that are older than the user's stale
//!   age are dropped from the view (the engine runs with the longest age
//!   offered, so changing the setting needs no restart).
//! * **History.** One [`History`] fed from every snapshot's fresh entries
//!   (stale ones would only repeat their last value); it keeps the longest
//!   window offered (30 min) so a wider graph window shows what was
//!   already heard. Nothing is persisted.
//! * **Verdict.** The engine computes the advice's verdict per snapshot
//!   without memory; the view replaces it with the one after hysteresis
//!   (`Advice::verdict_after` the verdict shown before for the same
//!   connected BSSID), so a suggestion to move does not flicker on and off
//!   between scans. Everything that reads `snapshot().advice.verdict` (the
//!   ring's center, the advice card) sees that one.
//! * **Notes.** The engine's notes, newest last, at most [`MAX_NOTES`]
//!   distinct ones.
//! * **Serial.** [`AirView::serial`] changes whenever anything the ring or
//!   the table draws changes, so their caches key on it.
//!
//! The filter ([`Query`]) matches a substring of the SSID, the label, the
//! vendor, the band, the security and the generation, a BSSID typed with
//! any separators (or none), and a channel number typed alone ("36").

use std::collections::HashSet;
use std::sync::Arc;

use airring_core::Mac;
use airring_core::advice::Verdict;
use airring_core::bss::{BandCounts, Bss};
use airring_core::history::History;
use airring_core::types::Band;
use airring_engine::{Event, IfaceInfo, Note, Snapshot};

use crate::settings::{BandFilter, Column};

/// Seed of the `--demo` airspace (the engine's tests use the same).
pub const DEMO_SEED: u64 = 1;
/// Notes kept at most.
pub const MAX_NOTES: usize = 8;
/// The history keeps this much (the longest window offered), ms.
pub const HISTORY_KEEP_MS: u64 = 30 * 60 * 1000;

/// What the window shows in place of the ring and the table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    /// No event yet.
    #[default]
    Starting,
    /// Started, snapshots flow (or will).
    Running,
    /// Windows withholds Wi-Fi data (location consent).
    ConsentDenied,
    /// No Wi-Fi interface.
    NoAdapter,
    /// The active interface went away.
    AdapterGone,
    /// The scan loop ended.
    Stopped,
}

/// What the table and the filter need about one entry of the snapshot.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Index into the snapshot's `bss`.
    pub index: usize,
    /// Lower-case text the filter searches (SSID, vendor, band,
    /// security, generation, channel), one field per line.
    hay: String,
    /// The BSSID as 12 lower-case hex digits.
    mac_hex: String,
    /// Not heard by the last scan.
    pub stale: bool,
}

/// A parsed search box text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Lower-case, trimmed.
    text: String,
    /// The text as BSSID hex digits (separators removed), when it is one.
    mac: Option<String>,
    /// The text is a channel number alone.
    channel: Option<u16>,
}

impl Query {
    pub fn new(text: &str) -> Query {
        let text = text.trim().to_lowercase();
        let digits: String = text
            .chars()
            .filter(|c| !matches!(c, ':' | '-' | '.' | ' '))
            .collect();
        // A BSSID fragment: hex digits with a separator ("aa:bb"), or
        // letters and digits together ("aabb12"); a word alone ("cafe")
        // is a name.
        let separated = text.chars().any(|c| matches!(c, ':' | '-'));
        let mixed = digits.chars().any(|c| c.is_ascii_digit())
            && digits.chars().any(|c| c.is_ascii_alphabetic());
        let mac = (digits.len() >= 2
            && digits.chars().all(|c| c.is_ascii_hexdigit())
            && (separated || (mixed && digits.len() >= 4)))
            .then_some(digits);
        let channel = text.parse::<u16>().ok().filter(|&c| c > 0 && c <= 233);
        Query { text, mac, channel }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Whether a row matches (with the user's label of its BSSID).
    fn matches(&self, r: &Row, b: &Bss, label: Option<&str>) -> bool {
        if self.is_empty() {
            return true;
        }
        if let Some(ch) = self.channel
            && b.channel == ch
        {
            return true;
        }
        if let Some(m) = &self.mac
            && r.mac_hex.contains(m.as_str())
        {
            return true;
        }
        if label.is_some_and(|l| l.to_lowercase().contains(&self.text)) {
            return true;
        }
        r.hay.contains(&self.text)
    }
}

/// Counts for the status bar and the left panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Distinct network names (each hidden BSS counts as one).
    pub networks: usize,
    /// Access points (BSSIDs) in the view.
    pub aps: usize,
    /// Of those, not heard by the last scan.
    pub stale: usize,
    /// Hidden by the user.
    pub hidden: usize,
    /// Access points per band.
    pub bands: BandCounts,
}

/// One line of the table: a group header (group by SSID) or an entry.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A network name with several access points.
    Group {
        /// The raw SSID (empty for hidden networks).
        key: Vec<u8>,
        /// Its rows, in the table's order.
        members: Vec<usize>,
        /// Shown expanded.
        expanded: bool,
    },
    /// A row (index into [`AirView::rows`]); `child` = under a group.
    Row { row: usize, child: bool },
}

/// The airspace as the window shows it.
pub struct AirView {
    serial: u64,
    pub status: Status,
    pub paused: bool,
    pub interfaces: Vec<IfaceInfo>,
    pub active: Option<IfaceInfo>,
    snapshot: Option<Arc<Snapshot>>,
    rows: Vec<Row>,
    /// Snapshots applied so far.
    pub snapshots: u64,
    /// App time (seconds) when the latest snapshot arrived.
    pub snapshot_at: Option<f64>,
    pub history: History,
    pub notes: Vec<Note>,
    /// Drop stale entries older than this (ms since last heard).
    stale_ms: u64,
    /// The verdict shown last and the connected BSSID it was for.
    verdict_shown: Option<([u8; 6], Verdict)>,
}

impl Default for AirView {
    fn default() -> Self {
        AirView::new(60_000)
    }
}

impl AirView {
    pub fn new(stale_ms: u64) -> AirView {
        AirView {
            serial: 1,
            status: Status::Starting,
            paused: false,
            interfaces: Vec::new(),
            active: None,
            snapshot: None,
            rows: Vec::new(),
            snapshots: 0,
            snapshot_at: None,
            history: History::with_limits(
                airring_core::history::DEFAULT_MAX_SAMPLES,
                HISTORY_KEEP_MS,
                airring_core::history::DEFAULT_MAX_SERIES,
            ),
            notes: Vec::new(),
            stale_ms,
            verdict_shown: None,
        }
    }

    /// Changes whenever the drawn state changes.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    fn bump(&mut self) {
        self.serial = self.serial.wrapping_add(1);
    }

    /// The latest snapshot.
    pub fn snapshot(&self) -> Option<&Arc<Snapshot>> {
        self.snapshot.as_ref()
    }

    /// The snapshot's entries (empty before the first).
    pub fn bss(&self) -> &[Bss] {
        self.snapshot.as_ref().map_or(&[], |s| s.bss.as_slice())
    }

    /// The rows of the view (entries older than the stale age left out).
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The entry of a row.
    pub fn bss_of(&self, row: usize) -> Option<&Bss> {
        self.rows.get(row).and_then(|r| self.bss().get(r.index))
    }

    /// The row of a BSSID.
    pub fn row_of(&self, bssid: Mac) -> Option<usize> {
        let bss = self.bss();
        // The snapshot is sorted by BSSID: binary search, then map.
        let i = bss
            .binary_search_by(|b| b.bssid.cmp(&bssid))
            .ok()
            .or_else(|| {
                // Not sorted after all (a future engine): linear.
                bss.iter().position(|b| b.bssid == bssid)
            })?;
        self.rows.iter().position(|r| r.index == i)
    }

    /// The entry of a BSSID.
    pub fn find(&self, bssid: Mac) -> Option<&Bss> {
        self.row_of(bssid).and_then(|r| self.bss_of(r))
    }

    /// The BSSID the interface is connected to.
    pub fn connected_bssid(&self) -> Option<Mac> {
        self.snapshot
            .as_ref()
            .and_then(|s| s.connected_bssid)
            .map(Mac)
    }

    /// Whether a BSS is the connected one.
    pub fn is_connected(&self, b: &Bss) -> bool {
        b.connected || self.connected_bssid() == Some(b.bssid)
    }

    /// The connected entry, when it is in the list.
    pub fn connected(&self) -> Option<&Bss> {
        let c = self.connected_bssid()?;
        self.find(c)
    }

    /// Any 6 GHz entry in the view.
    pub fn has_6ghz(&self) -> bool {
        self.rows
            .iter()
            .any(|r| self.bss().get(r.index).is_some_and(|b| b.band == Band::G6))
    }

    /// Changes the stale age (the rows are rebuilt).
    pub fn set_stale_ms(&mut self, ms: u64) {
        if ms != self.stale_ms {
            self.stale_ms = ms;
            self.rebuild_rows();
            self.bump();
        }
    }

    /// Forgets everything that came from a scan loop (before a restart),
    /// the history included.
    pub fn reset(&mut self) {
        let stale = self.stale_ms;
        let serial = self.serial;
        *self = AirView::new(stale);
        self.serial = serial.wrapping_add(1);
    }

    /// Applies one event of the scan loop; `now` is the app clock.
    pub fn apply(&mut self, ev: Event, now: f64) {
        match ev {
            Event::Started { interfaces, active } => {
                self.interfaces = interfaces;
                if self.active.as_ref().is_some_and(|a| a.id != active.id) {
                    // Another adapter hears another air.
                    self.snapshot = None;
                    self.rows.clear();
                }
                self.active = Some(active);
                if self.status != Status::Running {
                    self.status = Status::Running;
                }
            }
            Event::Snapshot(mut s) => {
                self.status = Status::Running;
                self.settle_verdict(&mut s);
                self.history.push_scan(s.fresh(), s.at_ms);
                self.history.prune(s.at_ms);
                if self.active.as_ref().is_none_or(|a| a.id == s.iface.id) {
                    self.active = Some(s.iface.clone());
                }
                self.snapshot = Some(s);
                self.snapshots += 1;
                self.snapshot_at = Some(now);
                self.rebuild_rows();
            }
            Event::Note(n) => {
                self.notes.retain(|x| *x != n);
                self.notes.push(n);
                if self.notes.len() > MAX_NOTES {
                    self.notes.remove(0);
                }
            }
            Event::ConsentDenied => self.status = Status::ConsentDenied,
            Event::NoAdapter => {
                // Right after the active adapter went away, "gone" says
                // more than "none".
                if self.status != Status::AdapterGone {
                    self.status = Status::NoAdapter;
                }
                self.interfaces.clear();
                self.active = None;
                self.snapshot = None;
                self.rows.clear();
            }
            Event::AdapterGone => {
                self.status = Status::AdapterGone;
                self.snapshot = None;
                self.rows.clear();
            }
            Event::Paused(p) => self.paused = p,
            Event::Stopped => self.status = Status::Stopped,
        }
        self.bump();
    }

    /// Applies the verdict's hysteresis to a new snapshot (see the module
    /// docs): the snapshot is copied only when the verdict changes.
    fn settle_verdict(&mut self, s: &mut Arc<Snapshot>) {
        let previous = match (self.verdict_shown, s.connected_bssid) {
            (Some((m, v)), Some(c)) if m == c => Some(v),
            _ => None,
        };
        let v = s.advice.verdict_after(previous.as_ref());
        if v != s.advice.verdict {
            Arc::make_mut(s).advice.verdict = v;
        }
        self.verdict_shown = s.connected_bssid.map(|c| (c, v));
    }

    fn rebuild_rows(&mut self) {
        let Some(s) = &self.snapshot else {
            self.rows.clear();
            return;
        };
        let at = s.at_ms;
        self.rows = s
            .bss
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.stale || b.age_ms(at) <= self.stale_ms)
            .map(|(i, b)| Row::new(i, b))
            .collect();
    }

    /// Counts over the view (hidden access points left out).
    pub fn counts(&self, hidden: &HashSet<Mac>) -> Counts {
        let mut c = Counts::default();
        let mut names: HashSet<&[u8]> = HashSet::new();
        for r in &self.rows {
            let Some(b) = self.bss().get(r.index) else {
                continue;
            };
            if hidden.contains(&b.bssid) {
                c.hidden += 1;
                continue;
            }
            c.aps += 1;
            if r.stale {
                c.stale += 1;
            }
            c.bands.add(b.band);
            // Each hidden network counts once; names count once each.
            if b.hidden || names.insert(b.ssid.as_slice()) {
                c.networks += 1;
            }
        }
        c
    }

    /// Which rows pass the filter, the band chip, "show stale" and the
    /// hidden list (aligned with [`AirView::rows`]).
    pub fn visible(
        &self,
        q: &Query,
        band: BandFilter,
        show_stale: bool,
        hidden: &HashSet<Mac>,
        label: &dyn Fn(Mac) -> Option<String>,
    ) -> Vec<bool> {
        let bss = self.bss();
        self.rows
            .iter()
            .map(|r| {
                let Some(b) = bss.get(r.index) else {
                    return false;
                };
                (show_stale || !r.stale)
                    && band.admits(b.band)
                    && !hidden.contains(&b.bssid)
                    && q.matches(r, b, label(b.bssid).as_deref())
            })
            .collect()
    }

    /// The visible rows' indices sorted by a table column (ties by signal,
    /// then BSSID). `pinned` and `label` feed the Marker and SSID columns.
    pub fn sorted(
        &self,
        visible: &[bool],
        col: Column,
        ascending: bool,
        pinned: &HashSet<Mac>,
        hidden_name: &str,
    ) -> Vec<usize> {
        let bss = self.bss();
        let rows = &self.rows;
        let mut idx: Vec<usize> = (0..rows.len())
            .filter(|&i| visible.get(i).copied().unwrap_or(false))
            .collect();
        let get = |i: usize| &bss[rows[i].index];
        let connected = self.connected_bssid();
        // Missing values sort last in either direction.
        fn opt<T: Ord>(a: Option<T>, b: Option<T>, asc: bool) -> std::cmp::Ordering {
            match (a, b) {
                (Some(x), Some(y)) if asc => x.cmp(&y),
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        }
        let name = |b: &Bss| b.ssid_or(hidden_name).to_lowercase();
        idx.sort_by(|&a, &b| {
            let (x, y) = (get(a), get(b));
            let primary = match col {
                Column::Marker => {
                    let rank = |b: &Bss| {
                        u8::from(connected == Some(b.bssid) || b.connected) * 2
                            + u8::from(pinned.contains(&b.bssid))
                    };
                    // "Ascending" puts the marked ones first.
                    opt(Some(rank(y)), Some(rank(x)), ascending)
                }
                Column::Ssid => opt(
                    (!x.hidden).then(|| name(x)),
                    (!y.hidden).then(|| name(y)),
                    ascending,
                ),
                Column::Bssid => opt(Some(x.bssid), Some(y.bssid), ascending),
                Column::Vendor => opt(
                    x.vendor.map(str::to_lowercase),
                    y.vendor.map(str::to_lowercase),
                    ascending,
                ),
                Column::Band => opt(Some(x.band), Some(y.band), ascending),
                Column::Channel => opt(
                    Some((x.band, x.channel)),
                    Some((y.band, y.channel)),
                    ascending,
                ),
                Column::Width => opt(
                    x.width_known.then_some(x.width.mhz()),
                    y.width_known.then_some(y.width.mhz()),
                    ascending,
                ),
                Column::Signal => opt(Some(x.rssi_dbm), Some(y.rssi_dbm), ascending),
                Column::Security => opt(
                    Some((x.security.auth, x.security.transition)),
                    Some((y.security.auth, y.security.transition)),
                    ascending,
                ),
                Column::Generation => opt(Some(x.generation), Some(y.generation), ascending),
                Column::Load => opt(
                    x.bss_load.map(|l| l.utilization),
                    y.bss_load.map(|l| l.utilization),
                    ascending,
                ),
                Column::LastSeen => opt(
                    Some(std::cmp::Reverse(x.last_seen_ms)),
                    Some(std::cmp::Reverse(y.last_seen_ms)),
                    ascending,
                ),
            };
            primary
                .then_with(|| y.rssi_dbm.cmp(&x.rssi_dbm))
                .then_with(|| x.bssid.cmp(&y.bssid))
        });
        idx
    }

    /// The table's lines for an order: with `group` off, one line per row;
    /// with it on, rows of one network name (two or more) under a group
    /// line at the place of its first member, members shown when the group
    /// is in `expanded`. Hidden networks form one group.
    pub fn items(&self, order: &[usize], group: bool, expanded: &HashSet<Vec<u8>>) -> Vec<Item> {
        if !group {
            return order
                .iter()
                .map(|&row| Item::Row { row, child: false })
                .collect();
        }
        let key = |row: usize| -> Vec<u8> {
            self.bss_of(row)
                .map(|b| if b.hidden { Vec::new() } else { b.ssid.clone() })
                .unwrap_or_default()
        };
        let mut groups: Vec<(Vec<u8>, Vec<usize>)> = Vec::new();
        let mut pos: std::collections::HashMap<Vec<u8>, usize> = Default::default();
        for &row in order {
            let k = key(row);
            match pos.get(&k) {
                Some(&g) => groups[g].1.push(row),
                None => {
                    pos.insert(k.clone(), groups.len());
                    groups.push((k, vec![row]));
                }
            }
        }
        let mut out = Vec::with_capacity(order.len() + groups.len());
        for (k, members) in groups {
            if members.len() == 1 {
                out.push(Item::Row {
                    row: members[0],
                    child: false,
                });
                continue;
            }
            let open = expanded.contains(&k);
            out.push(Item::Group {
                key: k,
                members: members.clone(),
                expanded: open,
            });
            if open {
                out.extend(
                    members
                        .into_iter()
                        .map(|row| Item::Row { row, child: true }),
                );
            }
        }
        out
    }
}

impl Row {
    fn new(index: usize, b: &Bss) -> Row {
        let mut hay = String::new();
        for part in [
            b.ssid_display.as_deref().unwrap_or(""),
            b.vendor.unwrap_or(""),
            b.band.label(),
            airring_core::export::auth_label(b.security.auth),
            b.generation.label(),
            b.wps_name.as_deref().unwrap_or(""),
        ] {
            hay.push_str(&part.to_lowercase());
            hay.push('\n');
        }
        let mac_hex: String = b.bssid.0.iter().map(|x| format!("{x:02x}")).collect();
        Row {
            index,
            hay,
            mac_hex,
            stale: b.stale,
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use airring_core::bss::BssSet;
    use airring_engine::{ConnInfo, ScanWait};

    /// The demo airspace at `t_ms`, merged like the engine does.
    pub fn demo_snapshot(seq: u64, t_ms: u64) -> Arc<Snapshot> {
        let air = airring_core::synth::demo_airspace(DEMO_SEED);
        let mut set = BssSet::new();
        set.merge(&air.observations(t_ms), t_ms);
        let bss: Vec<Bss> = set.iter().cloned().collect();
        let connected = bss.iter().find(|b| b.connected).map(|b| b.bssid.0);
        let advice =
            airring_core::advice::advise(bss.iter().filter(|b| !b.stale), connected.map(Mac));
        Arc::new(Snapshot {
            seq,
            at_ms: t_ms,
            iface: iface("a"),
            stale: bss.iter().map(|b| b.stale).collect(),
            bss,
            connection: connected.map(|c| ConnInfo {
                ssid: Some("HomeNet".into()),
                bssid: c,
                signal_quality: 80,
                rssi_dbm: Some(-52),
                rx_rate_kbps: 866_700,
                tx_rate_kbps: 650_000,
                phy: "802.11ax".into(),
                auth: "WPA3-Personal".into(),
                cipher: "CCMP".into(),
            }),
            connected_bssid: connected,
            advice,
            scan: ScanWait::Completed,
            from_cache: false,
        })
    }

    pub fn iface(id: &str) -> IfaceInfo {
        IfaceInfo {
            id: id.into(),
            description: "Demo Wi-Fi adapter".into(),
            connected: true,
            state: "connected".into(),
            six_ghz: true,
        }
    }

    fn started(v: &mut AirView) {
        v.apply(
            Event::Started {
                interfaces: vec![iface("a"), iface("b")],
                active: iface("a"),
            },
            0.0,
        );
    }

    fn all(v: &AirView) -> Vec<bool> {
        v.visible(
            &Query::default(),
            BandFilter::All,
            true,
            &HashSet::new(),
            &|_| None,
        )
    }

    #[test]
    fn the_verdict_settles_per_connected_network() {
        let mut v = AirView::default();
        let s = demo_snapshot(1, 6_000);
        let own = s.connected_bssid.unwrap();
        assert_eq!(s.advice.verdict, Verdict::Fine);
        v.apply(Event::Snapshot(Arc::clone(&s)), 0.0);
        // An unchanged verdict keeps the engine's snapshot (no copy).
        assert!(Arc::ptr_eq(v.snapshot().unwrap(), &s));
        assert_eq!(v.verdict_shown, Some((own, Verdict::Fine)));
        // A suggestion shown for another network does not carry over, and
        // one that no longer holds is dropped.
        let stale_better = Verdict::Better {
            channel: 149,
            width: airring_core::types::ChannelWidth::W80,
            gain: 0.5,
        };
        for who in [[9u8; 6], own] {
            v.verdict_shown = Some((who, stale_better));
            v.apply(Event::Snapshot(demo_snapshot(2, 11_000)), 1.0);
            assert_eq!(v.snapshot().unwrap().advice.verdict, Verdict::Fine);
        }
        // An engine verdict the hysteresis overrides is replaced in a copy.
        let mut odd = Snapshot::clone(&demo_snapshot(3, 16_000));
        odd.advice.verdict = stale_better;
        let odd = Arc::new(odd);
        v.apply(Event::Snapshot(Arc::clone(&odd)), 2.0);
        assert!(!Arc::ptr_eq(v.snapshot().unwrap(), &odd));
        assert_eq!(v.snapshot().unwrap().advice.verdict, Verdict::Fine);
    }

    #[test]
    fn events_drive_the_status_and_the_rows() {
        let mut v = AirView::new(60_000);
        assert_eq!(v.status, Status::Starting);
        let s0 = v.serial();
        started(&mut v);
        assert_eq!(v.status, Status::Running);
        assert_eq!(v.interfaces.len(), 2);
        assert_ne!(v.serial(), s0);
        v.apply(Event::Snapshot(demo_snapshot(1, 10_000)), 1.0);
        assert_eq!(v.snapshots, 1);
        assert_eq!(v.snapshot_at, Some(1.0));
        assert!(v.rows().len() > 30, "{}", v.rows().len());
        assert_eq!(v.rows().len(), v.bss().len());
        let c = v.connected().expect("the demo is connected");
        assert!(v.is_connected(c));
        assert_eq!(v.row_of(c.bssid).and_then(|r| v.bss_of(r)), Some(c));
        // Every fresh entry got a history sample.
        assert_eq!(v.history.len(), v.bss().iter().filter(|b| !b.stale).count());
        // Consent denied: its screen until the next snapshot.
        v.apply(Event::ConsentDenied, 2.0);
        assert_eq!(v.status, Status::ConsentDenied);
        v.apply(Event::Snapshot(demo_snapshot(2, 15_000)), 3.0);
        assert_eq!(v.status, Status::Running);
        assert_eq!(v.snapshots, 2);
        // Adapter gone: the list goes, the history stays.
        v.apply(Event::AdapterGone, 4.0);
        assert_eq!(v.status, Status::AdapterGone);
        assert!(v.rows().is_empty() && v.snapshot().is_none());
        assert!(!v.history.is_empty());
        // "No adapter" right after "gone" keeps the more telling "gone".
        v.apply(Event::NoAdapter, 5.0);
        assert_eq!(v.status, Status::AdapterGone);
        assert!(v.interfaces.is_empty() && v.active.is_none());
        v.apply(Event::ConsentDenied, 5.5);
        v.apply(Event::NoAdapter, 5.6);
        assert_eq!(v.status, Status::NoAdapter);
        v.apply(Event::Paused(true), 6.0);
        assert!(v.paused);
        v.apply(Event::Stopped, 7.0);
        assert_eq!(v.status, Status::Stopped);
        v.reset();
        assert!(v.history.is_empty() && v.snapshots == 0);
    }

    #[test]
    fn notes_are_bounded_and_distinct() {
        let mut v = AirView::default();
        for i in 0..20 {
            v.apply(Event::Note(Note::ScanFailed(i)), 0.0);
            v.apply(Event::Note(Note::ScanTimedOut), 0.0);
        }
        assert_eq!(v.notes.len(), MAX_NOTES);
        assert_eq!(v.notes.last(), Some(&Note::ScanTimedOut));
        assert_eq!(
            v.notes.iter().filter(|n| **n == Note::ScanTimedOut).count(),
            1
        );
    }

    #[test]
    fn another_adapter_clears_the_list() {
        let mut v = AirView::default();
        started(&mut v);
        v.apply(Event::Snapshot(demo_snapshot(1, 10_000)), 1.0);
        assert!(!v.rows().is_empty());
        v.apply(
            Event::Started {
                interfaces: vec![iface("a"), iface("b")],
                active: iface("b"),
            },
            2.0,
        );
        assert!(v.rows().is_empty());
        assert_eq!(v.active.as_ref().map(|a| a.id.as_str()), Some("b"));
    }

    #[test]
    fn stale_entries_follow_the_stale_age() {
        let mut v = AirView::new(300_000);
        started(&mut v);
        // A snapshot with every entry stale, last heard 90 s before.
        let mut s = (*demo_snapshot(1, 10_000)).clone();
        for b in &mut s.bss {
            b.stale = true;
        }
        s.at_ms = 100_000;
        v.apply(Event::Snapshot(Arc::new(s)), 1.0);
        let n = v.rows().len();
        assert!(n > 0);
        assert!(v.rows().iter().all(|r| r.stale));
        v.set_stale_ms(60_000);
        assert!(v.rows().is_empty());
        v.set_stale_ms(120_000);
        assert_eq!(v.rows().len(), n);
        // Stale rows hide with "show stale" off.
        let vis = v.visible(
            &Query::default(),
            BandFilter::All,
            false,
            &HashSet::new(),
            &|_| None,
        );
        assert!(vis.iter().all(|&x| !x));
        assert_eq!(v.counts(&HashSet::new()).stale, n);
    }

    #[test]
    fn filter_band_and_hidden() {
        let mut v = AirView::default();
        started(&mut v);
        v.apply(Event::Snapshot(demo_snapshot(1, 10_000)), 1.0);
        let total = v.rows().len();
        let count = |vis: Vec<bool>| vis.iter().filter(|&&x| x).count();
        assert_eq!(count(all(&v)), total);
        // A band chip.
        let g24 = count(v.visible(
            &Query::default(),
            BandFilter::G2_4,
            true,
            &HashSet::new(),
            &|_| None,
        ));
        let counts = v.counts(&HashSet::new());
        assert_eq!(g24, counts.bands.g2_4);
        assert!(g24 > 0 && g24 < total);
        // A BSSID typed with dashes, a part of it, a vendor.
        let b = v.bss_of(0).unwrap().clone();
        let typed = b.bssid.to_string().replace(':', "-");
        let q = Query::new(&typed);
        let hits = v.visible(&q, BandFilter::All, true, &HashSet::new(), &|_| None);
        assert!(hits[0]);
        assert_eq!(count(hits), 1);
        // A channel number alone.
        let q = Query::new(&b.channel.to_string());
        let hits = v.visible(&q, BandFilter::All, true, &HashSet::new(), &|_| None);
        assert!(hits[0]);
        // A label.
        let q = Query::new("kitchen");
        let lab = |m: Mac| (m == b.bssid).then(|| "Kitchen AP".to_string());
        let hits = v.visible(&q, BandFilter::All, true, &HashSet::new(), &lab);
        assert_eq!(count(hits), 1);
        // SSID text, case-insensitive.
        if let Some(name) = &b.ssid_display {
            let q = Query::new(&name.to_uppercase());
            assert!(v.visible(&q, BandFilter::All, true, &HashSet::new(), &|_| None)[0]);
        }
        // Hidden by the user: out of the view and counted apart.
        let hidden: HashSet<Mac> = [b.bssid].into();
        assert!(!v.visible(&Query::default(), BandFilter::All, true, &hidden, &|_| None)[0]);
        let c = v.counts(&hidden);
        assert_eq!((c.aps, c.hidden), (total - 1, 1));
        assert!(c.networks > 0 && c.networks <= c.aps);
    }

    #[test]
    fn sorting_by_every_column() {
        let mut v = AirView::default();
        started(&mut v);
        v.apply(Event::Snapshot(demo_snapshot(1, 10_000)), 1.0);
        let vis = all(&v);
        let none = HashSet::new();
        // Signal, strongest first.
        let order = v.sorted(&vis, Column::Signal, false, &none, "‹hidden›");
        assert_eq!(order.len(), v.rows().len());
        let rssi: Vec<i32> = order
            .iter()
            .map(|&r| v.bss_of(r).unwrap().rssi_dbm)
            .collect();
        assert!(rssi.windows(2).all(|w| w[0] >= w[1]), "{rssi:?}");
        let order = v.sorted(&vis, Column::Signal, true, &none, "‹hidden›");
        let rssi: Vec<i32> = order
            .iter()
            .map(|&r| v.bss_of(r).unwrap().rssi_dbm)
            .collect();
        assert!(rssi.windows(2).all(|w| w[0] <= w[1]));
        // Channel: by band, then channel.
        let order = v.sorted(&vis, Column::Channel, true, &none, "‹hidden›");
        let ch: Vec<(Band, u16)> = order
            .iter()
            .map(|&r| {
                let b = v.bss_of(r).unwrap();
                (b.band, b.channel)
            })
            .collect();
        assert!(ch.windows(2).all(|w| w[0] <= w[1]));
        // SSID: hidden networks last in both directions.
        for asc in [true, false] {
            let order = v.sorted(&vis, Column::Ssid, asc, &none, "‹hidden›");
            let hidden: Vec<bool> = order.iter().map(|&r| v.bss_of(r).unwrap().hidden).collect();
            let first_hidden = hidden.iter().position(|&h| h).unwrap_or(hidden.len());
            assert!(hidden[first_hidden..].iter().all(|&h| h), "asc={asc}");
        }
        // Marker: the connected one first, then the pinned.
        let pin = v.bss_of(5).unwrap().bssid;
        let pinned: HashSet<Mac> = [pin].into();
        let order = v.sorted(&vis, Column::Marker, true, &pinned, "‹hidden›");
        assert_eq!(v.bss_of(order[0]).map(|b| b.bssid), v.connected_bssid());
        assert_eq!(v.bss_of(order[1]).map(|b| b.bssid), Some(pin));
        // Every column sorts without panicking, deterministically.
        for c in Column::ALL {
            for asc in [true, false] {
                let a = v.sorted(&vis, c, asc, &none, "-");
                assert_eq!(a, v.sorted(&vis, c, asc, &none, "-"));
                assert_eq!(a.len(), vis.len());
            }
        }
    }

    #[test]
    fn grouping_by_ssid() {
        let mut v = AirView::default();
        started(&mut v);
        v.apply(Event::Snapshot(demo_snapshot(1, 10_000)), 1.0);
        let vis = all(&v);
        let order = v.sorted(&vis, Column::Signal, false, &HashSet::new(), "-");
        let flat = v.items(&order, false, &HashSet::new());
        assert_eq!(flat.len(), order.len());
        let grouped = v.items(&order, true, &HashSet::new());
        let groups: Vec<&Item> = grouped
            .iter()
            .filter(|i| matches!(i, Item::Group { .. }))
            .collect();
        assert!(
            !groups.is_empty(),
            "the demo has networks on several BSSIDs"
        );
        assert!(grouped.len() < order.len());
        // Every row is in exactly one place: a plain row or a group.
        let mut seen = 0;
        for i in &grouped {
            match i {
                Item::Group {
                    members, expanded, ..
                } => {
                    assert!(members.len() >= 2 && !expanded);
                    seen += members.len();
                }
                Item::Row { child, .. } => {
                    assert!(!child);
                    seen += 1;
                }
            }
        }
        assert_eq!(seen, order.len());
        // Expanding a group lists its members under it.
        let Item::Group { key, members, .. } = groups[0].clone() else {
            unreachable!()
        };
        let open: HashSet<Vec<u8>> = [key.clone()].into();
        let items = v.items(&order, true, &open);
        let at = items
            .iter()
            .position(|i| matches!(i, Item::Group { key: k, .. } if *k == key))
            .unwrap();
        for (k, m) in members.iter().enumerate() {
            assert_eq!(
                items[at + 1 + k],
                Item::Row {
                    row: *m,
                    child: true
                }
            );
        }
        // The group sits where its strongest member was.
        let first_member_pos = order.iter().position(|r| members.contains(r)).unwrap();
        let groups_before = items[..at]
            .iter()
            .filter(|i| matches!(i, Item::Group { .. }))
            .count();
        assert!(at <= first_member_pos + groups_before);
    }

    #[test]
    fn queries() {
        assert_eq!(Query::new("  AA:BB ").mac.as_deref(), Some("aabb"));
        assert_eq!(Query::new("cafe").mac, None, "letters without separators");
        assert_eq!(Query::new("36").channel, Some(36));
        assert_eq!(Query::new("0").channel, None);
        assert!(Query::new("   ").is_empty());
    }
}
