//! Windows host tests for `wlan` (agent W1, SPEC.md §2).
//!
//! Always run (read-only, no scan): interfaces enumerate and agree with
//! `netsh wlan show interfaces`; capability; the BSS list is `Ok` or
//! `PermissionDenied` and its entries respect the documented bounds; the
//! current connection agrees with the interface state; consent agrees
//! with the gated call; a notification registration is undone cleanly.
//!
//! Opt-in with `AIRRING_WLAN_TESTS=1`: a scan request (one `WlanScan`)
//! is answered by a notification within 10 s, and the BSS list agrees
//! with `netsh wlan show networks mode=bssid` in aggregate.
//!
//! Output is aggregate only: counts, channels, timings. No SSID, BSSID or
//! adapter description is printed.
//!
//! Run: `AIRRING_WIN_FIXED=1 [AIRRING_WLAN_TESTS=1] cargo test --target x86_64-pc-windows-gnu -p airring-win --test w1_wlan`
#![cfg(windows)]

use std::collections::BTreeSet;
use std::io;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use airring_win::wlan::{
    self, BSS_ENTRY_SIZE, Client, Consent, EventKind, Guid, Interface, InterfaceState, RawBss,
    SixGhzHint,
};

fn skip(test: &str, why: &str) {
    println!("SKIP {test}: {why}");
}

/// The client and its interfaces, or `None` (with a SKIP line) when the
/// WLAN service or a Wi-Fi adapter is missing.
fn setup(test: &str) -> Option<(Client, Vec<Interface>)> {
    let client = match Client::open() {
        Ok(c) => c,
        Err(e) => {
            skip(test, &format!("WlanOpenHandle failed: {e}"));
            return None;
        }
    };
    let list = client.interfaces().expect("WlanEnumInterfaces works");
    if list.is_empty() {
        skip(test, "no Wi-Fi interface");
        return None;
    }
    Some((client, list))
}

fn opted_in(test: &str, what: &str) -> bool {
    let on = std::env::var("AIRRING_WLAN_TESTS").is_ok_and(|v| v == "1");
    if !on {
        skip(test, &format!("set AIRRING_WLAN_TESTS=1 ({what})"));
    }
    on
}

/// Runs `netsh <args>` and returns its output, decoded lossily (the OEM
/// code page may garble localized labels; only ASCII is matched).
fn netsh(args: &[&str]) -> Option<String> {
    let out = Command::new("netsh.exe").args(args).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The first GUID anywhere in `line`.
fn find_guid(line: &str) -> Option<Guid> {
    let b = line.as_bytes();
    (0..b.len().saturating_sub(35)).find_map(|i| line.get(i..i + 36)?.parse().ok())
}

/// Band channel of a center frequency in kHz (2.4 / 5 / 6 GHz).
fn channel_of(khz: u32) -> Option<u32> {
    let mhz = khz / 1000;
    match mhz {
        2484 => Some(14),
        2407..=2472 => Some((mhz - 2407) / 5),
        5000..=5895 => Some((mhz - 5000) / 5),
        5935 => Some(2),
        5950..=7125 => Some((mhz - 5950) / 5),
        _ => None,
    }
}

/// Number of entries whose IE blob does not end exactly at an element
/// boundary.
fn truncated_blobs(list: &[RawBss]) -> usize {
    list.iter()
        .filter(|b| {
            let mut rest = b.ie.as_slice();
            loop {
                match rest {
                    [] => return false,
                    [_, len, tail @ ..] => match tail.get(usize::from(*len)..) {
                        Some(r) => rest = r,
                        None => return true,
                    },
                    [_] => return true,
                }
            }
        })
        .count()
}

#[test]
fn interfaces_enumerate_and_match_netsh() {
    let Some((client, list)) = setup("interfaces_enumerate_and_match_netsh") else {
        return;
    };
    assert_eq!(client.negotiated_version(), 2);
    let ours: BTreeSet<Guid> = list.iter().map(|i| i.guid).collect();
    assert_eq!(ours.len(), list.len(), "GUIDs are unique");
    for iface in &list {
        assert_ne!(iface.guid, Guid::default());
        assert!(!iface.description.is_empty());
        assert!(
            !matches!(iface.state, InterfaceState::Other(_)),
            "{:?}",
            iface.state
        );
    }
    let states: Vec<&str> = list.iter().map(|i| i.state.label()).collect();
    println!("interfaces = {}, states = {states:?}", list.len());
    match netsh(&["wlan", "show", "interfaces"]) {
        Some(text) => {
            let theirs: BTreeSet<Guid> = text.lines().filter_map(find_guid).collect();
            if theirs.is_empty() {
                skip(
                    "interfaces_enumerate_and_match_netsh",
                    "netsh printed no GUID",
                );
            } else {
                assert_eq!(ours, theirs, "interface GUIDs agree with netsh");
            }
        }
        None => skip(
            "interfaces_enumerate_and_match_netsh",
            "netsh.exe did not run",
        ),
    }
}

#[test]
fn capability_lists_phy_types() {
    let Some((client, list)) = setup("capability_lists_phy_types") else {
        return;
    };
    for iface in &list {
        let cap = client.capability(iface.guid).expect("capability");
        assert!(!cap.phy_types.is_empty());
        assert!(cap.phy_types.len() <= 64);
        let has_he = cap
            .phy_types
            .iter()
            .any(|p| matches!(p, wlan::Phy::He | wlan::Phy::Eht));
        assert_eq!(cap.six_ghz == SixGhzHint::Possible, has_he);
        let labels: Vec<&str> = cap.phy_types.iter().map(|p| p.label()).collect();
        println!(
            "type = {}, PHY = {labels:?}, 6 GHz = {:?}",
            cap.interface_type, cap.six_ghz
        );
    }
    // A GUID that is not an interface is an error, not a panic.
    let bogus = Guid([0x5a; 16]);
    // It is the "adapter gone" error everywhere, also for the connection
    // query (not "not connected").
    let errors = [
        ("capability", client.capability(bogus).map(drop)),
        ("bss_list", client.bss_list(bogus).map(drop)),
        (
            "current_connection",
            client.current_connection(bogus).map(drop),
        ),
        ("rssi", client.rssi(bogus).map(drop)),
    ];
    for (call, r) in errors {
        let e = r.expect_err(call);
        println!("unknown GUID: {call} -> Win32 {:?}", e.raw_os_error());
        assert!(wlan::is_interface_gone(&e), "{call}: {e}");
    }
}

#[test]
fn bss_list_is_ok_or_denied_and_bounded() {
    let test = "bss_list_is_ok_or_denied_and_bounded";
    let Some((client, list)) = setup(test) else {
        return;
    };
    let iface = &list[0];
    let t = Instant::now();
    let r = client.bss_list(iface.guid);
    let ms = t.elapsed().as_secs_f64() * 1e3;
    match r {
        Ok(entries) => {
            for b in &entries {
                assert!(b.ssid.len() <= 32);
                assert!(b.rates.len() <= 126);
                assert!(!b.ie_out_of_bounds || b.ie.is_empty());
                // The IEs live in the same allocation as the entries; one
                // blob can never be larger than a sane list.
                assert!(b.ie.len() < 64 << 20);
                assert!((0..=100).contains(&b.link_quality), "{}", b.link_quality);
                assert!((-127..=0).contains(&b.rssi_dbm), "{}", b.rssi_dbm);
                assert!(b.center_khz == 0 || channel_of(b.center_khz).is_some());
            }
            let oob = entries.iter().filter(|b| b.ie_out_of_bounds).count();
            let with_ie = entries.iter().filter(|b| !b.ie.is_empty()).count();
            let channels: BTreeSet<u32> = entries
                .iter()
                .filter_map(|b| channel_of(b.center_khz))
                .collect();
            println!(
                "entries = {} ({ms:.1} ms, {} bytes of entries), with IE = {with_ie}, IE out of bounds = {oob}, truncated blobs = {}, channels = {channels:?}",
                entries.len(),
                entries.len() * BSS_ENTRY_SIZE,
                truncated_blobs(&entries)
            );
            assert_eq!(oob, 0, "the driver's IE ranges lie inside the list");
        }
        Err(e) => {
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
            assert_eq!(e.raw_os_error(), Some(5));
            skip(test, "location consent denied (ERROR_ACCESS_DENIED)");
        }
    }
}

#[test]
fn consent_agrees_with_the_gated_call() {
    let Some((client, list)) = setup("consent_agrees_with_the_gated_call") else {
        return;
    };
    for iface in &list {
        let consent = wlan::consent_state(&client, iface.guid);
        let direct = Consent::from_result(&client.bss_list(iface.guid));
        assert_eq!(consent, direct);
        println!("consent = {consent:?}");
    }
}

#[test]
fn current_connection_agrees_with_state() {
    let test = "current_connection_agrees_with_state";
    let Some((client, list)) = setup(test) else {
        return;
    };
    for iface in &list {
        match client.current_connection(iface.guid) {
            Ok(Some(c)) => {
                assert!(c.ssid.len() <= 32);
                assert!(c.signal_quality <= 100);
                println!(
                    "connected: state = {}, PHY = {}, rx = {} kbit/s, tx = {} kbit/s, auth = {}, rssi opcode = {:?}, channel opcode = {:?}",
                    c.state.label(),
                    c.phy.label(),
                    c.rx_rate_kbps,
                    c.tx_rate_kbps,
                    wlan::auth_algorithm_name(c.auth_algorithm),
                    client.rssi(iface.guid).ok().flatten(),
                    client.channel(iface.guid).ok().flatten(),
                );
            }
            Ok(None) => {
                assert_ne!(iface.state, InterfaceState::Connected);
                assert_eq!(client.rssi(iface.guid).ok().flatten(), None);
                assert_eq!(client.channel(iface.guid).ok().flatten(), None);
                println!("not connected (state {})", iface.state.label());
            }
            Err(e) => {
                assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
                skip(test, "location consent denied");
            }
        }
    }
}

#[test]
fn notification_registration_is_undone_on_drop() {
    // Register and unregister repeatedly; Drop must neither hang nor
    // crash, and the receiver sees the channel closed afterwards.
    for _ in 0..20 {
        let (tx, rx) = mpsc::channel::<wlan::WlanEvent>();
        let client = match Client::open_with_events(tx) {
            Ok(c) => c,
            Err(e) => {
                skip(
                    "notification_registration_is_undone_on_drop",
                    &e.to_string(),
                );
                return;
            }
        };
        drop(client);
        // Every sender is gone (the boxed one was freed by Drop).
        loop {
            match rx.try_recv() {
                Ok(_) => continue,
                Err(mpsc::TryRecvError::Disconnected) => break,
                Err(mpsc::TryRecvError::Empty) => panic!("context not freed"),
            }
        }
    }
}

#[test]
fn scan_is_answered_by_a_notification() {
    let test = "scan_is_answered_by_a_notification";
    if !opted_in(test, "requests a scan") {
        return;
    }
    let (tx, rx) = mpsc::channel();
    let client = Client::open_with_events(tx).expect("open with events");
    let Some(iface) = client.interfaces().expect("interfaces").into_iter().next() else {
        skip(test, "no Wi-Fi interface");
        return;
    };
    let t0 = Instant::now();
    if let Err(e) = client.scan(iface.guid) {
        if e.kind() == io::ErrorKind::PermissionDenied {
            skip(test, "location consent denied");
            return;
        }
        panic!("WlanScan: {e}");
    }
    let deadline = t0 + Duration::from_secs(10);
    let mut seen = Vec::new();
    let result = loop {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            break None;
        };
        match rx.recv_timeout(left) {
            Ok(ev) => {
                seen.push(ev.kind);
                if ev.iface == iface.guid
                    && matches!(
                        ev.kind,
                        EventKind::ScanComplete | EventKind::ScanFail { .. }
                    )
                {
                    break Some(ev);
                }
            }
            Err(_) => break None,
        }
    };
    let ev = result.unwrap_or_else(|| panic!("no scan result within 10 s; saw {seen:?}"));
    assert!(ev.at >= t0);
    println!(
        "{:?} after {} ms (events before it: {})",
        ev.kind,
        ev.at.duration_since(t0).as_millis(),
        seen.len() - 1
    );
}

/// netsh's view: (BSSID count, channel set). The channel of a BSSID block
/// is its "Channel" line, or (localized output) the first value after the
/// BSSID line that is a bare integer 1..=233: Signal ends in "%", the
/// radio type and band carry letters, and Channel comes before the BSS
/// Load numbers.
fn parse_netsh_networks(text: &str) -> (usize, BTreeSet<u32>) {
    let mut count = 0usize;
    let mut channels = BTreeSet::new();
    let mut want_channel = false;
    for line in text.lines() {
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let label = label.trim();
        let value = value.trim();
        if label.contains("BSSID") {
            count += 1;
            want_channel = true;
            continue;
        }
        if !want_channel {
            continue;
        }
        if let Ok(ch) = value.parse::<u32>()
            && (1..=233).contains(&ch)
        {
            channels.insert(ch);
            want_channel = false;
        }
    }
    (count, channels)
}

#[test]
fn netsh_parser_handles_english_and_unknown_labels() {
    let en = "SSID 1 : x\n    BSSID 1                 : 02:00:00:00:00:01\n         Signal             : 80%\n         Radio type         : 802.11n\n         Band               : 2.4 GHz\n         Channel            : 6\n         Bss Load:\n             Connected Stations:        3\n";
    assert_eq!(parse_netsh_networks(en), (1, BTreeSet::from([6])));
    let other = "    BSSID 1   : 02:00:00:00:00:02\n   Sygnal  : 40%\n   Typ    : 802.11ac\n   Pasmo  : 5 GHz\n   Kanal  : 149\n   Stacje : 4\n    BSSID 2   : 02:00:00:00:00:03\n   Sygnal  : 40%\n   Kanal  : 36\n";
    assert_eq!(parse_netsh_networks(other), (2, BTreeSet::from([36, 149])));
}

#[test]
fn bss_list_agrees_with_netsh() {
    let test = "bss_list_agrees_with_netsh";
    if !opted_in(test, "compares with netsh") {
        return;
    }
    let Some((client, list)) = setup(test) else {
        return;
    };
    let iface = &list[0];
    let before = match client.bss_list(iface.guid) {
        Ok(l) => l,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            skip(test, "location consent denied");
            return;
        }
        Err(e) => panic!("bss_list: {e}"),
    };
    let Some(text) = netsh(&["wlan", "show", "networks", "mode=bssid"]) else {
        skip(test, "netsh.exe did not run");
        return;
    };
    let after = client.bss_list(iface.guid).expect("bss_list");
    let (netsh_count, netsh_channels) = parse_netsh_networks(&text);
    if netsh_count == 0 && !before.is_empty() {
        skip(test, "netsh lists no BSSID (location consent for netsh?)");
        return;
    }
    // netsh lists infrastructure networks only.
    let infra = |l: &[RawBss]| {
        l.iter()
            .filter(|b| b.bss_type == wlan::BssType::Infrastructure)
            .count()
    };
    let lo = infra(&before).min(infra(&after));
    let hi = infra(&before).max(infra(&after));
    let ours: BTreeSet<u32> = before
        .iter()
        .chain(&after)
        .filter_map(|b| channel_of(b.center_khz))
        .collect();
    println!(
        "ours = {lo}..={hi} BSS on channels {ours:?}; netsh = {netsh_count} BSSID lines on channels {netsh_channels:?}"
    );
    // The two reads race with the service's own updates: allow a margin.
    let tol = 2.max(hi / 4);
    assert!(
        netsh_count + tol >= lo && netsh_count <= hi + tol,
        "count: ours {lo}..={hi}, netsh {netsh_count}"
    );
    let missing = netsh_channels.difference(&ours).count();
    assert!(
        missing <= 1.max(netsh_channels.len() / 4),
        "netsh channels not seen by us: {missing}"
    );
}
