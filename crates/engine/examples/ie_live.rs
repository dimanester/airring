//! Real-data check of the element parser and the BSS model (M1 gate).
//!
//! Reads the BSS list the adapter already holds, runs
//! `Bss::from_observation` on every entry and prints **aggregates only**:
//! counts per band, width (known / unknown), generation and security,
//! how often the primary channel from the center frequency disagrees with
//! the DS Parameter / HT Operation / HE 6 GHz primary, element shapes
//! (truncated, capped, malformed RSN) and parse times. It never prints an
//! SSID, a BSSID, a WPS string or a country code.
//!
//! ```text
//! ie_live            the cached list (no radio activity)
//! ie_live --scan     one WlanScan first, then wait up to 5 s for scan_complete
//! ie_live --demo     the same report over the synthetic demo airspace
//! ```
//!
//! Run on the Windows host from WSL:
//! `AIRRING_WIN_FIXED=1 cargo run --target x86_64-pc-windows-gnu -p airring-engine --example ie_live`
//!
//! Read-only: the only call with an effect is the optional single
//! `WlanScan`.

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use airring_core::bss::{Bss, Observation};
use airring_core::export::{auth_label, generation_label, pmf_label, width_label};
use airring_core::{chan, ie, oui, synth};
use airring_win::wlan::{Client, EventKind, RawBss};

/// Seed of the demo airspace for `--demo`.
const DEMO_SEED: u64 = 1;
/// How long `--scan` waits for the scan notification.
const SCAN_WAIT: Duration = Duration::from_secs(5);
/// Repetitions per entry for the averaged parse time.
const REPEAT: u32 = 1000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    let scan = args.iter().any(|a| a == "--scan");
    if args
        .iter()
        .any(|a| !matches!(a.as_str(), "--demo" | "--scan"))
    {
        eprintln!("usage: ie_live [--scan | --demo]");
        return ExitCode::from(2);
    }
    let observations = if demo {
        println!("source: synthetic demo airspace (seed {DEMO_SEED})");
        synth::demo_airspace(DEMO_SEED).observations(0)
    } else {
        match live(scan) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(1);
            }
        }
    };
    report(&observations);
    ExitCode::SUCCESS
}

/// Reads the live list of the first interface (after one scan if asked).
fn live(scan: bool) -> Result<Vec<Observation>, String> {
    let err = |e: std::io::Error| match e.raw_os_error() {
        Some(code) => format!("{:?} (Win32 {code})", e.kind()),
        None => format!("{:?}: {e}", e.kind()),
    };
    let (tx, rx) = mpsc::channel();
    let client = Client::open_with_events(tx).map_err(err)?;
    let iface = client
        .interfaces()
        .map_err(err)?
        .into_iter()
        .next()
        .ok_or("no Wi-Fi interface")?;
    if scan {
        let t0 = Instant::now();
        client.scan(iface.guid).map_err(err)?;
        let deadline = t0 + SCAN_WAIT;
        let outcome = loop {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                break "timeout".to_string();
            };
            match rx.recv_timeout(left) {
                Ok(ev)
                    if ev.iface == iface.guid
                        && matches!(
                            ev.kind,
                            EventKind::ScanComplete
                                | EventKind::ScanFail { .. }
                                | EventKind::ScanListRefresh
                        ) =>
                {
                    break format!(
                        "{:?} after {} ms",
                        ev.kind,
                        ev.at.saturating_duration_since(t0).as_millis()
                    );
                }
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break "timeout".to_string(),
                Err(RecvTimeoutError::Disconnected) => break "channel closed".to_string(),
            }
        };
        println!("scan: {outcome}");
    } else {
        println!("source: cached BSS list (no scan requested)");
    }
    let connected = client
        .current_connection(iface.guid)
        .ok()
        .flatten()
        .map(|c| c.bssid);
    let t = Instant::now();
    let list = client.bss_list(iface.guid).map_err(err)?;
    println!(
        "bss_list: {} entries, read + copy {:.2} ms, IE out of bounds {}",
        list.len(),
        t.elapsed().as_secs_f64() * 1e3,
        list.iter().filter(|b| b.ie_out_of_bounds).count()
    );
    Ok(list
        .iter()
        .map(|b| observation(b, connected == Some(b.bssid)))
        .collect())
}

/// The engine's mapping of a raw entry to the model input.
fn observation(b: &RawBss, connected: bool) -> Observation {
    Observation {
        bssid: b.bssid,
        ssid: b.ssid.clone(),
        phy_type: u32::try_from(b.phy_type.raw()).unwrap_or(0),
        rssi_dbm: b.rssi_dbm,
        link_quality: u8::try_from(b.link_quality.min(100)).unwrap_or(100),
        center_khz: b.center_khz,
        beacon_period: b.beacon_period,
        capability: b.capability,
        in_reg_domain: b.in_reg_domain,
        ie: b.ie.clone(),
        seen_ms: 0,
        connected,
    }
}

/// Agree / disagree / absent counter of one channel cross-check.
#[derive(Default)]
struct Check {
    agree: usize,
    disagree: usize,
    absent: usize,
}

impl Check {
    fn add(&mut self, primary: u16, other: Option<u8>) {
        match other {
            Some(c) if u16::from(c) == primary => self.agree += 1,
            Some(_) => self.disagree += 1,
            None => self.absent += 1,
        }
    }
}

impl std::fmt::Display for Check {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "agree {}, disagree {}, absent {}",
            self.agree, self.disagree, self.absent
        )
    }
}

fn bump<K: Ord>(map: &mut BTreeMap<K, usize>, key: K) {
    *map.entry(key).or_default() += 1;
}

fn print_map<K: std::fmt::Display>(title: &str, map: &BTreeMap<K, usize>) {
    let parts: Vec<String> = map.iter().map(|(k, n)| format!("{k} {n}")).collect();
    println!(
        "{title}: {}",
        if parts.is_empty() {
            "-".to_string()
        } else {
            parts.join(", ")
        }
    );
}

/// Parses every observation and prints the aggregates.
fn report(observations: &[Observation]) {
    let n = observations.len();
    let mut ok = 0usize;
    let mut rejected_out_of_band = 0usize;
    let mut rejected_other = 0usize;
    let mut with_ie = 0usize;
    let mut band: BTreeMap<String, usize> = BTreeMap::new();
    let mut width: BTreeMap<String, usize> = BTreeMap::new();
    let mut generation: BTreeMap<String, usize> = BTreeMap::new();
    let mut gen_source: BTreeMap<&str, usize> = BTreeMap::new();
    let mut security: BTreeMap<String, usize> = BTreeMap::new();
    let mut streams: BTreeMap<String, usize> = BTreeMap::new();
    let mut shapes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ds = Check::default();
    let mut ht = Check::default();
    let mut he6 = Check::default();
    let mut channel_fallback = 0usize;
    let mut primary_outside_range = 0usize;
    let (mut ssid_same, mut ssid_differs, mut ssid_hidden) = (0usize, 0usize, 0usize);
    let mut max_parse = Duration::ZERO;
    let mut max_model = Duration::ZERO;
    let mut total_avg = Duration::ZERO;
    let mut max_avg = Duration::ZERO;
    let mut element_counts: Vec<u16> = Vec::new();

    // The vendor table is decoded on first use; keep that out of the timings.
    let t = Instant::now();
    let vendors = oui::table().is_some();
    println!(
        "vendor table loaded: {vendors} ({:.1} ms, not counted below)",
        t.elapsed().as_secs_f64() * 1e3
    );

    for obs in observations {
        with_ie += usize::from(!obs.ie.is_empty());
        let t = Instant::now();
        let s = ie::parse(&obs.ie);
        max_parse = max_parse.max(t.elapsed());
        let t = Instant::now();
        let model = Bss::from_observation(obs);
        max_model = max_model.max(t.elapsed());
        let t = Instant::now();
        for _ in 0..REPEAT {
            std::hint::black_box(Bss::from_observation(std::hint::black_box(obs)));
        }
        let avg = t.elapsed() / REPEAT;
        total_avg += avg;
        max_avg = max_avg.max(avg);
        element_counts.push(s.element_count);
        if s.truncated {
            bump(&mut shapes, "truncated");
        }
        if s.capped {
            bump(&mut shapes, "capped");
        }
        if s.rsn.as_ref().is_some_and(|r| r.malformed) {
            bump(&mut shapes, "rsn malformed");
        }
        if s.wpa.as_ref().is_some_and(|r| r.malformed) {
            bump(&mut shapes, "wpa malformed");
        }
        for (flag, name) in [
            (s.has_ht, "ht"),
            (s.has_vht, "vht"),
            (s.has_he, "he"),
            (s.has_eht, "eht"),
            (s.bss_load.is_some(), "bss load"),
            (s.country.is_some(), "country"),
            (
                s.wps_name.is_some() || s.wps_manufacturer.is_some(),
                "wps text",
            ),
            (s.only_dsss_rates, "dsss-only rates"),
            (s.owe_transition, "owe transition"),
            (s.roaming.k || s.roaming.v || s.roaming.r, "k/v/r"),
        ] {
            if flag {
                bump(&mut shapes, name);
            }
        }

        let Some(b) = model else {
            if chan::band_of(obs.center_khz / 1000).is_none() {
                rejected_out_of_band += 1;
            } else {
                rejected_other += 1;
            }
            continue;
        };
        ok += 1;
        bump(&mut band, b.band.label().to_string());
        bump(
            &mut width,
            format!(
                "{} {}{}",
                b.band.label(),
                width_label(b.width),
                if b.width_known { "" } else { " (unknown)" }
            ),
        );
        bump(&mut generation, generation_label(b.generation).to_string());
        let from_ie = s.generation(b.band);
        bump(
            &mut gen_source,
            if from_ie == b.generation {
                "elements"
            } else {
                "PHY type (elements said less)"
            },
        );
        bump(
            &mut security,
            format!(
                "{}{} pmf={}",
                auth_label(b.security.auth),
                if b.security.transition {
                    " (transition)"
                } else {
                    ""
                },
                pmf_label(b.security.pmf)
            ),
        );
        bump(
            &mut streams,
            b.max_streams
                .map_or_else(|| "?".to_string(), |v| v.to_string()),
        );

        // Channel cross-checks against the primary from the OS frequency.
        let from_freq = chan::channel_of(obs.center_khz / 1000).map(|(_, c)| c);
        if from_freq != Some(b.channel) {
            channel_fallback += 1;
        }
        let primary = b.channel;
        ds.add(primary, s.ds_channel);
        ht.add(primary, s.ht.map(|h| h.primary));
        he6.add(primary, s.he_6ghz.map(|h| h.primary));
        let in_range = b
            .ranges
            .first()
            .is_some_and(|r| (r.lo_mhz..=r.hi_mhz).contains(&b.center_mhz));
        primary_outside_range += usize::from(!in_range);

        let os = &obs.ssid;
        let el = s.ssid.as_deref();
        if b.hidden {
            ssid_hidden += 1;
        } else if os.is_empty() || el.is_none_or(|e| e == os.as_slice()) {
            ssid_same += 1;
        } else {
            ssid_differs += 1;
        }
    }

    println!("entries {n}, with IE {with_ie}, parsed ok {ok}");
    println!(
        "rejected: outside every band {rejected_out_of_band}, in band but no channel {rejected_other}"
    );
    print_map("band", &band);
    print_map("width", &width);
    print_map("generation", &generation);
    print_map("generation taken from", &gen_source);
    print_map("security", &security);
    print_map("max spatial streams", &streams);
    print_map("elements", &shapes);
    println!("primary vs DS Parameter channel: {ds}");
    println!("primary vs HT Operation primary: {ht}");
    println!("primary vs HE 6 GHz primary: {he6}");
    println!("channel taken from DS (center not a channel center): {channel_fallback}");
    println!("first range does not hold the center frequency: {primary_outside_range}");
    println!("SSID: OS and element agree {ssid_same}, differ {ssid_differs}, hidden {ssid_hidden}");
    element_counts.sort_unstable();
    if let (Some(lo), Some(hi)) = (element_counts.first(), element_counts.last()) {
        println!("elements per entry: {lo}..={hi}");
    }
    let us = |d: Duration| d.as_secs_f64() * 1e6;
    println!(
        "parse time (first call): ie::parse max {:.1} us, from_observation max {:.1} us",
        us(max_parse),
        us(max_model)
    );
    if n > 0 {
        let count = u32::try_from(n).unwrap_or(u32::MAX);
        println!(
            "from_observation over {REPEAT} repeats: mean {:.2} us, max per entry {:.2} us",
            us(total_avg / count),
            us(max_avg)
        );
    }
}
