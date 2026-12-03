//! Measurement tool for `airring-win::wlan` (SPEC.md §2, Windows host).
//!
//! Prints **aggregates only**: counts per band, channel, PHY type and
//! element ID, timings, histograms. It never prints an SSID, a BSSID or
//! the adapter description.
//!
//! ```text
//! wlan_probe interfaces                     interfaces, state, PHY types
//! wlan_probe consent                        location consent per interface
//! wlan_probe scan-once                      one WlanScan: latency, BSS count before/after
//! wlan_probe throttle <interval_s> <dur_s>  repeated scans (interval >= 1 s, duration <= 60 s)
//! wlan_probe bss-stats [--scan]             statistics of the cached BSS list
//! wlan_probe connection                     the current connection (no SSID/BSSID)
//! wlan_probe listen <dur_s>                 no scans: notifications and list age (<= 300 s)
//! ```
//!
//! Run on the Windows host from WSL:
//! `AIRRING_WIN_FIXED=1 cargo run --target x86_64-pc-windows-gnu -p airring-win --example wlan_probe -- scan-once`
//!
//! It is read-only: the only call with an effect is `WlanScan`, at most one
//! per second.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use airring_win::wlan::{
    self, Client, EventKind, Guid, Interface, RawBss, WlanEvent, auth_algorithm_name,
    cipher_algorithm_name,
};

/// Seconds between 1601-01-01 (FILETIME) and 1970-01-01.
const FILETIME_UNIX_OFFSET_S: u64 = 11_644_473_600;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or_default();
    let result = match cmd {
        "interfaces" => cmd_interfaces(),
        "consent" => cmd_consent(),
        "scan-once" => cmd_scan_once(),
        "throttle" => cmd_throttle(rest),
        "bss-stats" => cmd_bss_stats(rest),
        "connection" => cmd_connection(),
        "listen" => cmd_listen(rest),
        _ => {
            eprintln!(
                "usage: wlan_probe interfaces | consent | scan-once | throttle <interval_s> <duration_s> | bss-stats [--scan] | connection | listen <duration_s>"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type Res = Result<(), String>;

fn err_text(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => format!("{:?} (Win32 {code})", e.kind()),
        None => format!("{:?}: {e}", e.kind()),
    }
}

/// The client and the first interface.
fn first_iface(client: &Client) -> Result<Interface, String> {
    let list = client.interfaces().map_err(|e| err_text(&e))?;
    list.into_iter()
        .next()
        .ok_or_else(|| "no Wi-Fi interface".to_string())
}

fn cmd_interfaces() -> Res {
    let t = Instant::now();
    let client = Client::open().map_err(|e| err_text(&e))?;
    let open_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let list = client.interfaces().map_err(|e| err_text(&e))?;
    let enum_ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "negotiated_version = {}, open {open_ms:.2} ms, enum {enum_ms:.2} ms",
        client.negotiated_version()
    );
    println!("interfaces = {}", list.len());
    for (i, iface) in list.iter().enumerate() {
        println!(
            "  #{i}: state = {}, description = {} chars",
            iface.state.label(),
            iface.description.chars().count()
        );
        match client.capability(iface.guid) {
            Ok(cap) => {
                let phys: Vec<&str> = cap.phy_types.iter().map(|p| p.label()).collect();
                println!(
                    "      interface_type = {}, 802.11d = {}, PHY types ({}) = {}, 6 GHz hint = {:?}",
                    cap.interface_type,
                    cap.dot11d_supported,
                    phys.len(),
                    phys.join(", "),
                    cap.six_ghz
                );
            }
            Err(e) => println!("      capability: {}", err_text(&e)),
        }
    }
    Ok(())
}

fn cmd_consent() -> Res {
    let client = Client::open().map_err(|e| err_text(&e))?;
    let list = client.interfaces().map_err(|e| err_text(&e))?;
    for (i, iface) in list.iter().enumerate() {
        let t = Instant::now();
        let consent = wlan::consent_state(&client, iface.guid);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let raw = match client.bss_list(iface.guid) {
            Ok(l) => format!("bss_list Ok ({} entries)", l.len()),
            Err(e) => format!("bss_list {}", err_text(&e)),
        };
        let conn = match client.current_connection(iface.guid) {
            Ok(Some(_)) => "current_connection Ok(Some)".to_string(),
            Ok(None) => "current_connection Ok(None)".to_string(),
            Err(e) => format!("current_connection {}", err_text(&e)),
        };
        println!("#{i}: consent = {consent:?} ({ms:.2} ms); {raw}; {conn}");
    }
    Ok(())
}

/// Waits for the first scan_complete / scan_fail for `iface` after
/// `since`; other events are counted in `seen`.
fn wait_scan_result(
    rx: &Receiver<WlanEvent>,
    iface: Guid,
    since: Instant,
    timeout: Duration,
    seen: &mut BTreeMap<String, usize>,
) -> Option<(EventKind, Duration)> {
    let deadline = since + timeout;
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        match rx.recv_timeout(left) {
            Ok(ev) => {
                *seen.entry(kind_name(ev.kind)).or_default() += 1;
                if ev.iface == iface
                    && matches!(
                        ev.kind,
                        EventKind::ScanComplete | EventKind::ScanFail { .. }
                    )
                {
                    return Some((ev.kind, ev.at.saturating_duration_since(since)));
                }
            }
            Err(RecvTimeoutError::Timeout) => return None,
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn kind_name(k: EventKind) -> String {
    match k {
        EventKind::ScanFail { reason } => format!("ScanFail(reason {reason:#x})"),
        EventKind::Other(code) => format!("Other({code})"),
        other => format!("{other:?}"),
    }
}

fn cmd_scan_once() -> Res {
    let (tx, rx) = mpsc::channel();
    let client = Client::open_with_events(tx).map_err(|e| err_text(&e))?;
    let iface = first_iface(&client)?;
    println!("interface state = {}", iface.state.label());
    let before = client.bss_list(iface.guid).map_err(|e| err_text(&e))?;
    let mut seen = BTreeMap::new();
    let t0 = Instant::now();
    let r = client.scan(iface.guid);
    let call_ms = t0.elapsed().as_secs_f64() * 1e3;
    match r {
        Ok(()) => println!("WlanScan Ok (call {call_ms:.2} ms)"),
        Err(e) => println!("WlanScan {} (call {call_ms:.2} ms)", err_text(&e)),
    }
    match wait_scan_result(&rx, iface.guid, t0, Duration::from_secs(10), &mut seen) {
        Some((kind, d)) => println!("result: {} after {} ms", kind_name(kind), d.as_millis()),
        None => println!("result: none within 10 s"),
    }
    // Collect what else arrives shortly after (scan_list_refresh?).
    let settle = Instant::now() + Duration::from_millis(1500);
    while let Some(left) = settle.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(ev) => {
                let ms = ev.at.saturating_duration_since(t0).as_millis();
                println!("  later event: {} at +{ms} ms", kind_name(ev.kind));
                *seen.entry(kind_name(ev.kind)).or_default() += 1;
            }
            Err(_) => break,
        }
    }
    let after = client.bss_list(iface.guid).map_err(|e| err_text(&e))?;
    let set = |l: &[RawBss]| l.iter().map(|b| b.bssid).collect::<BTreeSet<_>>();
    let (sb, sa) = (set(&before), set(&after));
    println!(
        "BSS before = {}, after = {}, new = {}, gone = {}",
        before.len(),
        after.len(),
        sa.difference(&sb).count(),
        sb.difference(&sa).count()
    );
    println!("events: {seen:?}");
    Ok(())
}

/// Fingerprints of a list: the set of BSSIDs, and everything that changes
/// with a fresh observation (RSSI, host timestamp).
fn fingerprints(list: &[RawBss]) -> (u64, u64) {
    let mut ids: Vec<[u8; 6]> = list.iter().map(|b| b.bssid).collect();
    ids.sort_unstable();
    let mut h1 = DefaultHasher::new();
    ids.hash(&mut h1);
    let mut obs: Vec<([u8; 6], i32, u64)> = list
        .iter()
        .map(|b| (b.bssid, b.rssi_dbm, b.host_timestamp))
        .collect();
    obs.sort_unstable();
    let mut h2 = DefaultHasher::new();
    obs.hash(&mut h2);
    (h1.finish(), h2.finish())
}

/// Now as FILETIME ticks (100 ns since 1601).
fn filetime_now() -> u64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (since.as_secs() + FILETIME_UNIX_OFFSET_S) * 10_000_000 + u64::from(since.subsec_nanos() / 100)
}

/// Ages (ms) of the newest and the median entry by `host_timestamp`;
/// `None` when the timestamps do not look like FILETIMEs of the last day.
fn ages_ms(list: &[RawBss]) -> Option<(i64, i64)> {
    let now = filetime_now() as i64;
    let mut ages: Vec<i64> = list
        .iter()
        .map(|b| (now - b.host_timestamp as i64) / 10_000)
        .collect();
    if ages.is_empty() {
        return None;
    }
    ages.sort_unstable();
    let newest = *ages.first()?;
    let median = *ages.get(ages.len() / 2)?;
    if !(-60_000..86_400_000).contains(&newest) {
        return None;
    }
    Some((newest, median))
}

fn summary(v: &mut [i64]) -> String {
    if v.is_empty() {
        return "n/a".into();
    }
    v.sort_unstable();
    let p = |q: f64| {
        v.get(((v.len() - 1) as f64 * q).round() as usize)
            .copied()
            .unwrap_or(0)
    };
    format!(
        "n={} min={} p50={} p90={} max={}",
        v.len(),
        p(0.0),
        p(0.5),
        p(0.9),
        p(1.0)
    )
}

/// A finite number of seconds (`inf` and `NaN` would make
/// `Duration::from_secs_f64` panic).
fn secs_arg(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn cmd_throttle(args: &[String]) -> Res {
    let interval: f64 = args
        .first()
        .and_then(|s| secs_arg(s))
        .ok_or("throttle <interval_s> <duration_s>")?;
    let duration: f64 = args
        .get(1)
        .and_then(|s| secs_arg(s))
        .ok_or("throttle <interval_s> <duration_s>")?;
    // Safety limits for the author's PC: at most one scan per second and
    // one minute per run.
    let interval = Duration::from_secs_f64(interval.clamp(1.0, 60.0));
    let duration = Duration::from_secs_f64(duration.clamp(1.0, 60.0));
    let (tx, rx) = mpsc::channel();
    let client = Client::open_with_events(tx).map_err(|e| err_text(&e))?;
    let iface = first_iface(&client)?;
    println!(
        "interval = {:.1} s, duration = {:.0} s, interface state = {}",
        interval.as_secs_f64(),
        duration.as_secs_f64(),
        iface.state.label()
    );

    let start = Instant::now();
    let mut requests = 0usize;
    let mut refused: BTreeMap<String, usize> = BTreeMap::new();
    let mut completes = 0usize;
    let mut fails: BTreeMap<u32, usize> = BTreeMap::new();
    let mut refreshes = 0usize;
    let mut others: BTreeMap<String, usize> = BTreeMap::new();
    let mut latency_ms: Vec<i64> = Vec::new();
    let mut pending: Option<Instant> = None;
    let mut accepted = 0usize;
    let mut last_result: Option<Instant> = None;
    let mut result_gap_ms: Vec<i64> = Vec::new();
    let mut reads = 0usize;
    let mut set_changes = 0usize;
    let mut obs_changes = 0usize;
    let mut newest_age: Vec<i64> = Vec::new();
    let mut median_age: Vec<i64> = Vec::new();
    let mut counts: Vec<i64> = Vec::new();
    let mut last_fp: Option<(u64, u64)> = None;
    let mut read_errors: BTreeMap<String, usize> = BTreeMap::new();
    let mut tick = 0u32;

    while start.elapsed() < duration {
        // Read the list as it is just before the next request.
        match client.bss_list(iface.guid) {
            Ok(list) => {
                reads += 1;
                counts.push(list.len() as i64);
                let fp = fingerprints(&list);
                if let Some((s, o)) = last_fp {
                    set_changes += usize::from(s != fp.0);
                    obs_changes += usize::from(o != fp.1);
                }
                last_fp = Some(fp);
                if let Some((n, m)) = ages_ms(&list) {
                    newest_age.push(n);
                    median_age.push(m);
                }
            }
            Err(e) => *read_errors.entry(err_text(&e)).or_default() += 1,
        }
        requests += 1;
        let t = Instant::now();
        match client.scan(iface.guid) {
            // Latency counts from the oldest request not answered yet:
            // requests made while a scan runs are merged into it.
            Ok(()) => {
                accepted += 1;
                pending.get_or_insert(t);
            }
            Err(e) => *refused.entry(err_text(&e)).or_default() += 1,
        }
        tick += 1;
        let next = start + interval.mul_f64(f64::from(tick));
        while let Some(left) = next.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(ev) if ev.iface == iface.guid => match ev.kind {
                    EventKind::ScanComplete | EventKind::ScanFail { .. } => {
                        if let EventKind::ScanFail { reason } = ev.kind {
                            *fails.entry(reason).or_default() += 1;
                        } else {
                            completes += 1;
                        }
                        if let Some(prev) = last_result.replace(ev.at) {
                            result_gap_ms
                                .push(ev.at.saturating_duration_since(prev).as_millis() as i64);
                        }
                        if let Some(p) = pending.take() {
                            latency_ms.push(ev.at.saturating_duration_since(p).as_millis() as i64);
                        }
                    }
                    EventKind::ScanListRefresh => refreshes += 1,
                    other => *others.entry(kind_name(other)).or_default() += 1,
                },
                Ok(ev) => {
                    *others
                        .entry(format!("other iface {}", kind_name(ev.kind)))
                        .or_default() += 1
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return Err("event channel closed".into()),
            }
        }
    }
    println!("scan requests = {requests}, accepted = {accepted}, refused = {refused:?}");
    println!(
        "scan_complete = {completes}, scan_fail = {fails:?} (reason -> count), scan_list_refresh = {refreshes}"
    );
    println!("other events = {others:?}");
    println!(
        "latency oldest unanswered request -> complete/fail, ms: {}",
        summary(&mut latency_ms)
    );
    println!(
        "gap between successive complete/fail, ms: {}",
        summary(&mut result_gap_ms)
    );
    println!(
        "list reads = {reads} (errors {read_errors:?}); BSSID set changed {set_changes}x, observations changed {obs_changes}x between reads"
    );
    println!("BSS count per read: {}", summary(&mut counts));
    println!(
        "age of newest entry at read, ms: {}",
        summary(&mut newest_age)
    );
    println!(
        "age of median entry at read, ms: {}",
        summary(&mut median_age)
    );
    Ok(())
}

/// Band and channel of a center frequency in kHz.
fn band_channel(khz: u32) -> Option<(&'static str, u32)> {
    let mhz = khz / 1000;
    match mhz {
        2484 => Some(("2.4", 14)),
        2412..=2472 if (mhz - 2407).is_multiple_of(5) => Some(("2.4", (mhz - 2407) / 5)),
        5935 => Some(("6", 2)),
        5150..=5895 if mhz.is_multiple_of(5) => Some(("5", (mhz - 5000) / 5)),
        5955..=7115 if (mhz - 5950).is_multiple_of(5) => Some(("6", (mhz - 5950) / 5)),
        _ => None,
    }
}

/// One element: id, extension id (for id 255), body.
type Element<'a> = (u8, Option<u8>, &'a [u8]);

/// The elements of a blob: (id, ext id, body). Stops at a truncated one
/// and says so.
fn elements(ie: &[u8]) -> (Vec<Element<'_>>, bool) {
    let mut out = Vec::new();
    let mut rest = ie;
    loop {
        match rest {
            [] => return (out, false),
            [id, len, tail @ ..] => {
                let len = usize::from(*len);
                let Some(body) = tail.get(..len) else {
                    return (out, true);
                };
                let ext = if *id == 255 {
                    body.first().copied()
                } else {
                    None
                };
                out.push((*id, ext, body));
                rest = tail.get(len..).unwrap_or_default();
            }
            [_] => return (out, true),
        }
    }
}

/// Elements counted per entry in `bss-stats`.
const FEATURES: [&str; 10] = [
    "HT", "VHT", "HE", "EHT", "RSN", "WPA", "BSS Load", "Country", "WPS", "RNR",
];

/// Index into [`FEATURES`] of an element: HT Capabilities (45), VHT
/// Capabilities (191) or Operation (192), HE Capabilities (ext 35) or
/// Operation (ext 36), EHT Operation (ext 106) or Capabilities (ext 108),
/// RSN (48), the WPA vendor IE (00:50:F2 type 1), BSS Load (11), Country
/// (7), WPS (00:50:F2 type 4), Reduced Neighbor Report (201).
fn feature_of(id: u8, ext: Option<u8>, body: &[u8]) -> Option<usize> {
    match (id, ext) {
        (45, _) => Some(0),
        (191 | 192, _) => Some(1),
        (255, Some(35 | 36)) => Some(2),
        (255, Some(106 | 108)) => Some(3),
        (48, _) => Some(4),
        (221, _) if body.starts_with(&[0x00, 0x50, 0xf2, 0x01]) => Some(5),
        (11, _) => Some(6),
        (7, _) => Some(7),
        (221, _) if body.starts_with(&[0x00, 0x50, 0xf2, 0x04]) => Some(8),
        (201, _) => Some(9),
        _ => None,
    }
}

fn pct(n: usize, of: usize) -> String {
    if of == 0 {
        "n/a".into()
    } else {
        format!("{n}/{of} ({:.0} %)", n as f64 * 100.0 / of as f64)
    }
}

fn cmd_bss_stats(args: &[String]) -> Res {
    let (tx, rx) = mpsc::channel();
    let client = Client::open_with_events(tx).map_err(|e| err_text(&e))?;
    let iface = first_iface(&client)?;
    if args.iter().any(|a| a == "--scan") {
        let t0 = Instant::now();
        client.scan(iface.guid).map_err(|e| err_text(&e))?;
        let mut seen = BTreeMap::new();
        let r = wait_scan_result(&rx, iface.guid, t0, Duration::from_secs(10), &mut seen);
        println!(
            "scan first: {:?}",
            r.map(|(k, d)| (kind_name(k), d.as_millis()))
        );
    }
    let t = Instant::now();
    let list = client.bss_list(iface.guid).map_err(|e| err_text(&e))?;
    let read_ms = t.elapsed().as_secs_f64() * 1e3;
    let n = list.len();
    println!("entries = {n} (read + copy {read_ms:.2} ms)");

    let mut per_band: BTreeMap<&str, usize> = BTreeMap::new();
    let mut per_channel: BTreeMap<(&str, u32), usize> = BTreeMap::new();
    let mut unmapped = 0usize;
    let mut rssi_hist: BTreeMap<i32, usize> = BTreeMap::new();
    let mut phy: BTreeMap<&str, usize> = BTreeMap::new();
    let mut ids: BTreeMap<(u8, Option<u8>), usize> = BTreeMap::new();
    let mut ie_sizes: Vec<i64> = Vec::new();
    let (mut no_ie, mut oob, mut truncated) = (0usize, 0usize, 0usize);
    let (mut ds_agree, mut ds_disagree, mut ds_absent) = (0usize, 0usize, 0usize);
    let (mut ht_agree, mut ht_disagree) = (0usize, 0usize);
    let (mut ssid_ie_match, mut ssid_ie_mismatch) = (0usize, 0usize);
    let mut hidden = 0usize;
    let mut not_in_reg = 0usize;
    let mut beacon: BTreeMap<u16, usize> = BTreeMap::new();
    let mut rate_counts: Vec<i64> = Vec::new();
    let mut lq_minus_rssi: Vec<i64> = Vec::new();
    let mut features = [0usize; FEATURES.len()];

    for b in &list {
        let bc = band_channel(b.center_khz);
        match bc {
            Some((band, ch)) => {
                *per_band.entry(band).or_default() += 1;
                *per_channel.entry((band, ch)).or_default() += 1;
            }
            None => unmapped += 1,
        }
        *rssi_hist.entry(b.rssi_dbm.div_euclid(10) * 10).or_default() += 1;
        *phy.entry(b.phy_type.label()).or_default() += 1;
        *beacon.entry(b.beacon_period).or_default() += 1;
        rate_counts.push(b.rates.len() as i64);
        lq_minus_rssi.push(i64::from(b.link_quality as i32) - i64::from(b.rssi_dbm));
        hidden += usize::from(b.ssid.is_empty() || b.ssid.iter().all(|&c| c == 0));
        not_in_reg += usize::from(!b.in_reg_domain);
        oob += usize::from(b.ie_out_of_bounds);
        if b.ie.is_empty() {
            no_ie += 1;
        }
        ie_sizes.push(b.ie.len() as i64);
        let (els, trunc) = elements(&b.ie);
        truncated += usize::from(trunc);
        let mut present: BTreeSet<(u8, Option<u8>)> = BTreeSet::new();
        let mut ds: Option<u32> = None;
        let mut ht_primary: Option<u32> = None;
        let mut ssid_el: Option<&[u8]> = None;
        for &(id, ext, body) in &els {
            present.insert((id, ext));
            match id {
                0 => ssid_el = Some(body),
                3 => ds = body.first().map(|&c| u32::from(c)),
                61 => ht_primary = body.first().map(|&c| u32::from(c)),
                _ => {}
            }
        }
        // Count each feature once per entry.
        let mut marks = [false; FEATURES.len()];
        for &(id, ext, body) in &els {
            if let Some(m) = feature_of(id, ext, body).and_then(|i| marks.get_mut(i)) {
                *m = true;
            }
        }
        for (count, mark) in features.iter_mut().zip(marks) {
            *count += usize::from(mark);
        }
        for key in present {
            *ids.entry(key).or_default() += 1;
        }
        let center_ch = bc.map(|(_, ch)| ch);
        match (ds, center_ch) {
            (Some(d), Some(c)) if d == c => ds_agree += 1,
            (Some(_), _) => ds_disagree += 1,
            (None, _) => ds_absent += 1,
        }
        if let (Some(h), Some(c)) = (ht_primary, center_ch) {
            if h == c {
                ht_agree += 1;
            } else {
                ht_disagree += 1;
            }
        }
        if let Some(s) = ssid_el {
            if s == b.ssid.as_slice() {
                ssid_ie_match += 1;
            } else {
                ssid_ie_mismatch += 1;
            }
        }
    }

    println!("per band: {per_band:?}, unmapped center frequencies = {unmapped}");
    let chans: Vec<String> = per_channel
        .iter()
        .map(|((band, ch), c)| format!("{band}/{ch}:{c}"))
        .collect();
    println!("per channel: {}", chans.join(" "));
    let rh: Vec<String> = rssi_hist
        .iter()
        .map(|(lo, c)| format!("[{lo},{}):{c}", lo + 10))
        .collect();
    println!("RSSI dBm histogram: {}", rh.join(" "));
    println!("PHY types: {phy:?}");
    println!("beacon periods (TU): {beacon:?}");
    println!("rate count per entry: {}", summary(&mut rate_counts));
    println!("link_quality - rssi: {}", summary(&mut lq_minus_rssi));
    println!(
        "hidden (empty/zero SSID) = {}, not in reg domain = {}",
        pct(hidden, n),
        pct(not_in_reg, n)
    );
    println!(
        "IE: none = {}, out of bounds = {}, truncated walk = {}",
        pct(no_ie, n),
        pct(oob, n),
        pct(truncated, n)
    );
    println!("IE size bytes: {}", summary(&mut ie_sizes));
    for (name, count) in FEATURES.iter().zip(features) {
        println!("  with {name:<8} {}", pct(count, n));
    }
    let idl: Vec<String> = ids
        .iter()
        .map(|((id, ext), c)| match ext {
            Some(e) => format!("255/{e}:{c}"),
            None => format!("{id}:{c}"),
        })
        .collect();
    println!("element IDs (entries containing): {}", idl.join(" "));
    println!(
        "DS Parameter channel vs center_khz: agree = {ds_agree}, disagree = {ds_disagree}, no DS element = {ds_absent}"
    );
    println!("HT Operation primary vs center_khz: agree = {ht_agree}, disagree = {ht_disagree}");
    println!("SSID element vs ssid field: equal = {ssid_ie_match}, different = {ssid_ie_mismatch}");
    Ok(())
}

/// Requests nothing: records the notifications Windows sends on its own
/// (background scans) and the list age every 5 s.
fn cmd_listen(args: &[String]) -> Res {
    let duration: f64 = args
        .first()
        .and_then(|s| secs_arg(s))
        .ok_or("listen <duration_s>")?;
    let duration = Duration::from_secs_f64(duration.clamp(1.0, 300.0));
    let (tx, rx) = mpsc::channel();
    let client = Client::open_with_events(tx).map_err(|e| err_text(&e))?;
    let iface = first_iface(&client)?;
    println!(
        "listening {:.0} s, no scan requests, interface state = {}",
        duration.as_secs_f64(),
        iface.state.label()
    );
    let start = Instant::now();
    let mut events: BTreeMap<String, usize> = BTreeMap::new();
    let mut complete_at_s: Vec<i64> = Vec::new();
    let mut newest_age: Vec<i64> = Vec::new();
    let mut counts: Vec<i64> = Vec::new();
    let mut next_read = start;
    while start.elapsed() < duration {
        if Instant::now() >= next_read {
            if let Ok(list) = client.bss_list(iface.guid) {
                counts.push(list.len() as i64);
                if let Some((n, _)) = ages_ms(&list) {
                    newest_age.push(n);
                }
            }
            next_read += Duration::from_secs(5);
        }
        let left = next_read
            .saturating_duration_since(Instant::now())
            .min(duration.saturating_sub(start.elapsed()));
        match rx.recv_timeout(left) {
            Ok(ev) => {
                if ev.kind == EventKind::ScanComplete {
                    complete_at_s.push(ev.at.saturating_duration_since(start).as_secs() as i64);
                }
                *events.entry(kind_name(ev.kind)).or_default() += 1;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("event channel closed".into()),
        }
    }
    println!("events = {events:?}");
    println!("scan_complete at s = {complete_at_s:?}");
    println!("BSS count per read: {}", summary(&mut counts));
    println!("age of newest entry, ms: {}", summary(&mut newest_age));
    Ok(())
}

fn cmd_connection() -> Res {
    let client = Client::open().map_err(|e| err_text(&e))?;
    let iface = first_iface(&client)?;
    println!("interface state = {}", iface.state.label());
    match client.current_connection(iface.guid) {
        Ok(None) => println!("connected = no"),
        Ok(Some(c)) => {
            println!(
                "connected = yes, state = {}, PHY = {}, signal quality = {}, rx = {} kbit/s, tx = {} kbit/s",
                c.state.label(),
                c.phy.label(),
                c.signal_quality,
                c.rx_rate_kbps,
                c.tx_rate_kbps
            );
            println!(
                "security = {}, 802.1X = {}, auth = {}, cipher = {}, SSID length = {}",
                c.security_enabled,
                c.onex_enabled,
                auth_algorithm_name(c.auth_algorithm),
                cipher_algorithm_name(c.cipher_algorithm),
                c.ssid.len()
            );
        }
        Err(e) => println!("current_connection: {}", err_text(&e)),
    }
    match client.rssi(iface.guid) {
        Ok(v) => println!("rssi opcode: {v:?}"),
        Err(e) => println!("rssi opcode: {}", err_text(&e)),
    }
    match client.channel(iface.guid) {
        Ok(v) => println!("channel opcode: {v:?}"),
        Err(e) => println!("channel opcode: {}", err_text(&e)),
    }
    Ok(())
}
