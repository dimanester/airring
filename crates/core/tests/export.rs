//! CSV and JSON export of synthetic BSSs: formula guard, quoting, raw SSID
//! hex, JSON keys.

use airring_core::bss::{Bss, CAP_PRIVACY, Observation};
use airring_core::export::{CSV_HEADER, Clock, ExportMeta, SCHEMA, bss_json_line, to_csv, to_json};
use airring_core::ie::build::Builder;
use airring_core::types::{Auth, Pmf};

fn bss(last: u8, ssid: &[u8], rssi: i32, ie: Vec<u8>) -> Bss {
    let o = Observation {
        bssid: [0x50, 0xC7, 0xBF, 0x01, 0x02, last],
        ssid: ssid.to_vec(),
        phy_type: 0,
        rssi_dbm: rssi,
        link_quality: 66,
        center_khz: 5_220_000,
        beacon_period: 100,
        capability: 0x0001 | CAP_PRIVACY,
        in_reg_domain: true,
        ie,
        seen_ms: 10_000,
        connected: false,
    };
    Bss::from_observation(&o).unwrap()
}

fn full_ie() -> Vec<u8> {
    Builder::new()
        .ssid(b"x")
        .rates(true)
        .ht(44, 1, 2)
        .vht(1, 42, 0, 2)
        .he(None)
        .rsn(Auth::Wpa3Personal, true, Pmf::Capable)
        .country(*b"UA")
        .bss_load(5, 51)
        .finish()
}

fn clock() -> Clock {
    // Monotonic 60 s = 2026-11-28T12:00:00Z.
    Clock {
        unix_ms: 1_795_867_200_000,
        mono_ms: 60_000,
    }
}

#[test]
fn csv_rows_and_injection_guard() {
    let mut connected = bss(0x10, b"Flat, 12", -67, full_ie());
    connected.connected = true;
    connected.first_seen_ms = 0;
    let evil = bss(0x20, b"=cmd|' /C calc'!A0", -80, Vec::new());
    let semi = bss(0x30, b"a;@SUM(A1)", -81, Vec::new());
    let raw = bss(0x40, b"caf\xE9", -82, Vec::new());
    let hidden = bss(0x50, b"", -83, Vec::new());
    let csv = to_csv([&connected, &evil, &semi, &raw, &hidden], clock());
    let lines: Vec<&str> = csv.split("\r\n").collect();
    assert_eq!(lines.len(), 7, "{csv}");
    assert_eq!(lines[0], CSV_HEADER);
    assert_eq!(CSV_HEADER.split(',').count(), 22);
    assert_eq!(
        lines[1],
        "\"Flat, 12\",,false,50:C7:BF:01:02:10,false,TP-LINK,5,44,80,5220,-67,66,\
WPA3-Personal,true,capable,Wi-Fi 6,5,20,2026-11-28T11:59:00Z,2026-11-28T11:59:10Z,true,false"
    );
    // A formula in the SSID is neutralized; the negative RSSI we wrote
    // stays a number.
    assert!(
        lines[2].starts_with("'=cmd|' /C calc'!A0,,false,"),
        "{}",
        lines[2]
    );
    assert!(lines[2].contains(",-80,"));
    assert!(lines[3].starts_with("a;'@SUM(A1),"), "{}", lines[3]);
    // Not UTF-8: escaped display plus the raw hex.
    assert!(
        lines[4].starts_with("caf\\xE9,636166e9,false,"),
        "{}",
        lines[4]
    );
    // Hidden: empty SSID, hidden flag; unknown width is empty.
    assert!(
        lines[5].starts_with(",,true,50:C7:BF:01:02:50,"),
        "{}",
        lines[5]
    );
    let cells: Vec<&str> = lines[5].split(',').collect();
    assert_eq!(cells.len(), 22);
    assert_eq!(cells[8], "", "width unknown");
    assert_eq!(lines[6], "");
    // No line of the export, split at `;` the way a `;`-locale Excel does,
    // has a part that starts a formula.
    for line in &lines[1..] {
        for part in line.split([',', ';']) {
            let p = part.trim_start_matches([' ', '"']);
            if p.parse::<i64>().is_ok() {
                continue;
            }
            assert!(!p.starts_with(['=', '+', '-', '@']), "{line:?}: {part:?}");
        }
    }
}

/// The keys at one indentation level of pretty JSON, in text order,
/// within the `nth` object at that level (objects separated by a line of
/// less indentation).
fn keys_at(json: &str, indent: usize, nth: usize) -> Vec<String> {
    let mut objects: Vec<Vec<String>> = vec![Vec::new()];
    for line in json.lines() {
        let spaces = line.len() - line.trim_start().len();
        if spaces == indent && line.trim_start().starts_with('"') {
            let key = line
                .trim_start()
                .split('"')
                .nth(1)
                .unwrap_or("")
                .to_string();
            objects.last_mut().unwrap().push(key);
        } else if spaces < indent && !objects.last().unwrap().is_empty() {
            objects.push(Vec::new());
        }
    }
    objects
        .into_iter()
        .filter(|o| !o.is_empty())
        .nth(nth)
        .unwrap_or_default()
}

#[test]
fn json_snapshot_keys() {
    let mut a = bss(0x10, b"Flat-12", -67, full_ie());
    a.connected = true;
    let hidden = bss(0x50, b"", -83, Vec::new());
    let meta = ExportMeta {
        tool: "airring 0.1.0".into(),
        interface: "Demo adapter".into(),
        clock: clock(),
        notes: vec!["ScanThrottled".into()],
    };
    let json = to_json(&meta, [&a, &hidden]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    // `serde_json::Value` sorts keys; the documented order is checked on
    // the text.
    let top = keys_at(&json, 2, 0);
    assert_eq!(
        top,
        ["schema", "tool", "exported", "interface", "notes", "bss"]
    );
    assert_eq!(v["schema"], SCHEMA);
    assert_eq!(v["exported"], 1_795_867_200);
    let first = &v["bss"][0];
    let keys = keys_at(&json, 6, 0);
    assert_eq!(
        keys,
        [
            "ssid",
            "ssid_hex",
            "ssid_utf8",
            "hidden",
            "bssid",
            "bssid_private",
            "vendor",
            "ap_group",
            "band",
            "channel",
            "center_mhz",
            "width",
            "ranges",
            "rssi_dbm",
            "quality",
            "security",
            "generation",
            "phy_type",
            "beacon_period",
            "bss_load",
            "country",
            "wps_name",
            "wps_manufacturer",
            "max_streams",
            "first_seen",
            "last_seen",
            "connected",
            "stale",
        ]
    );
    assert_eq!(first["ssid"], "Flat-12");
    assert_eq!(first["ssid_hex"], "466c61742d3132");
    assert_eq!(first["bssid"], "50:C7:BF:01:02:10");
    assert_eq!(first["ap_group"], "50C7BF010210");
    assert_eq!(first["band"], "5");
    assert_eq!(first["width"], "80");
    assert_eq!(first["ranges"][0]["lo_mhz"], 5170);
    assert_eq!(first["security"]["auth"], "WPA3-Personal");
    assert_eq!(first["security"]["transition"], true);
    assert_eq!(first["bss_load"]["utilization_pct"], 20);
    assert_eq!(first["country"], "UA");
    assert_eq!(first["last_seen"], 1_795_867_150);
    assert_eq!(first["connected"], true);
    let h = &v["bss"][1];
    assert_eq!(h["ssid"], serde_json::Value::Null);
    assert_eq!(h["hidden"], true);
    assert_eq!(h["width"], serde_json::Value::Null);
    assert_eq!(h["bss_load"], serde_json::Value::Null);
    let line = bss_json_line(&a, clock());
    assert!(!line.contains('\n'));
    let lv: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(lv, *first);
}
