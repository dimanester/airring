//! The Native Wi-Fi API (`wlanapi.dll`), read-only (SPEC.md §1.2).
//!
//! * [`Client`] owns a `WlanOpenHandle` (client version 2) handle and
//!   closes it on drop. [`Client::open_with_events`] also registers for
//!   `WLAN_NOTIFICATION_SOURCE_ACM` notifications and forwards them as
//!   [`WlanEvent`]s to a channel.
//! * [`Client::interfaces`], [`Client::capability`]: the Wi-Fi interfaces
//!   and their PHY types.
//! * [`Client::scan`] asks Windows for a fresh scan (`WlanScan`, no SSID,
//!   no IE data); completion arrives as [`EventKind::ScanComplete`] or
//!   [`EventKind::ScanFail`].
//! * [`Client::bss_list`] copies `WlanGetNetworkBssList` into owned
//!   [`RawBss`] values, raw Information Elements included (parsing them is
//!   `airring-core`'s job). The copy is bounds-checked against the size of
//!   the list Windows returned ([`parse_bss_list`]).
//! * [`Client::current_connection`], [`Client::rssi`], [`Client::channel`]:
//!   the connected network, via `WlanQueryInterface`.
//! * [`consent_state`] tells whether Windows lets this process see Wi-Fi
//!   data (location consent, Windows 11 24H2 and later);
//!   [`open_location_settings`] shows the Settings page where the user can
//!   allow it.
//!
//! Nothing here connects, disconnects, changes a profile or a setting, or
//! reads a stored key: the only calls are `WlanOpenHandle`,
//! `WlanCloseHandle`, `WlanEnumInterfaces`, `WlanGetInterfaceCapability`,
//! `WlanQueryInterface` (read opcodes), `WlanScan`,
//! `WlanRegisterNotification`, `WlanGetNetworkBssList` and
//! `WlanFreeMemory`.
//!
//! **Errors** are `io::Error`s built from the Win32 code the call returned
//! (`raw_os_error()` keeps it). `ERROR_ACCESS_DENIED` (5) has the kind
//! [`io::ErrorKind::PermissionDenied`]: on Windows 11 24H2 and later it
//! means that location services are off or desktop apps may not use them.
//!
//! The pure parts (the BSS list layout, GUIDs, code mappings) are portable
//! and tested on every target; off Windows [`Client::open`] returns
//! [`io::ErrorKind::Unsupported`], so no other method can be reached.

// Radio and OS data pass through here: no indexing, unwrap or expect
// outside the tests.
#![cfg_attr(
    not(test),
    deny(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)
)]

use std::fmt;
use std::io;
use std::str::FromStr;
use std::sync::mpsc::Sender;
use std::time::Instant;

// ---------------------------------------------------------------------
// Value types
// ---------------------------------------------------------------------

/// An interface GUID, stored in the byte order of its text form
/// (`00112233-4455-6677-8899-aabbccddeeff` is `[0x00, 0x11, ..., 0xff]`).
///
/// Displays in lower case without braces (as `netsh wlan show
/// interfaces` prints it); parses with or without braces, in any case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Guid(pub [u8; 16]);

impl Guid {
    /// The GUID from Windows' `{Data1, Data2, Data3, Data4}` fields.
    pub fn from_fields(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> Guid {
        let [a0, a1, a2, a3] = d1.to_be_bytes();
        let [b0, b1] = d2.to_be_bytes();
        let [c0, c1] = d3.to_be_bytes();
        let [e0, e1, e2, e3, e4, e5, e6, e7] = d4;
        Guid([
            a0, a1, a2, a3, b0, b1, c0, c1, e0, e1, e2, e3, e4, e5, e6, e7,
        ])
    }

    /// The `{Data1, Data2, Data3, Data4}` fields of the GUID.
    pub fn fields(&self) -> (u32, u16, u16, [u8; 8]) {
        let [a0, a1, a2, a3, b0, b1, c0, c1, d @ ..] = self.0;
        (
            u32::from_be_bytes([a0, a1, a2, a3]),
            u16::from_be_bytes([b0, b1]),
            u16::from_be_bytes([c0, c1]),
            d,
        )
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

/// Why a string is not a GUID (see [`Guid`]'s `FromStr`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseGuidError;

impl fmt::Display for ParseGuidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a GUID (expected xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx)")
    }
}

impl std::error::Error for ParseGuidError {}

impl FromStr for Guid {
    type Err = ParseGuidError;

    /// Accepts `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`, optionally in
    /// braces, hex digits in any case.
    fn from_str(s: &str) -> Result<Guid, ParseGuidError> {
        let s = s.trim();
        let s = match s.strip_prefix('{') {
            Some(inner) => inner.strip_suffix('}').ok_or(ParseGuidError)?,
            None => s,
        };
        let bytes = s.as_bytes();
        if bytes.len() != 36 {
            return Err(ParseGuidError);
        }
        let mut out = [0u8; 16];
        let mut n = 0usize;
        let mut hi: Option<u8> = None;
        for (i, &c) in bytes.iter().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                if c != b'-' {
                    return Err(ParseGuidError);
                }
                continue;
            }
            let v = (c as char).to_digit(16).ok_or(ParseGuidError)? as u8;
            match hi.take() {
                None => hi = Some(v),
                Some(h) => {
                    let slot = out.get_mut(n).ok_or(ParseGuidError)?;
                    *slot = (h << 4) | v;
                    n += 1;
                }
            }
        }
        if n != 16 {
            return Err(ParseGuidError);
        }
        Ok(Guid(out))
    }
}

/// State of a Wi-Fi interface (`WLAN_INTERFACE_STATE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum InterfaceState {
    /// `wlan_interface_state_not_ready` (0).
    NotReady,
    /// `wlan_interface_state_connected` (1).
    Connected,
    /// `wlan_interface_state_ad_hoc_network_formed` (2).
    AdHocNetworkFormed,
    /// `wlan_interface_state_disconnecting` (3).
    Disconnecting,
    /// `wlan_interface_state_disconnected` (4).
    Disconnected,
    /// `wlan_interface_state_associating` (5).
    Associating,
    /// `wlan_interface_state_discovering` (6).
    Discovering,
    /// `wlan_interface_state_authenticating` (7).
    Authenticating,
    /// Any other value.
    Other(i32),
}

impl InterfaceState {
    /// Maps a raw `WLAN_INTERFACE_STATE`.
    pub fn from_raw(v: i32) -> InterfaceState {
        match v {
            0 => InterfaceState::NotReady,
            1 => InterfaceState::Connected,
            2 => InterfaceState::AdHocNetworkFormed,
            3 => InterfaceState::Disconnecting,
            4 => InterfaceState::Disconnected,
            5 => InterfaceState::Associating,
            6 => InterfaceState::Discovering,
            7 => InterfaceState::Authenticating,
            other => InterfaceState::Other(other),
        }
    }

    /// Short English label ("connected", "disconnected", ...).
    pub fn label(self) -> &'static str {
        match self {
            InterfaceState::NotReady => "not ready",
            InterfaceState::Connected => "connected",
            InterfaceState::AdHocNetworkFormed => "ad hoc network formed",
            InterfaceState::Disconnecting => "disconnecting",
            InterfaceState::Disconnected => "disconnected",
            InterfaceState::Associating => "associating",
            InterfaceState::Discovering => "discovering",
            InterfaceState::Authenticating => "authenticating",
            InterfaceState::Other(_) => "other",
        }
    }
}

/// 802.11 PHY type (`DOT11_PHY_TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Phy {
    /// `dot11_phy_type_unknown` / `any` (0).
    Unknown,
    /// FHSS (1).
    Fhss,
    /// DSSS, 802.11 (2).
    Dsss,
    /// Infrared baseband (3).
    IrBaseband,
    /// OFDM, 802.11a (4).
    Ofdm,
    /// HR/DSSS, 802.11b (5).
    HrDsss,
    /// ERP, 802.11g (6).
    Erp,
    /// HT, 802.11n / Wi-Fi 4 (7).
    Ht,
    /// VHT, 802.11ac / Wi-Fi 5 (8).
    Vht,
    /// DMG, 802.11ad (9).
    Dmg,
    /// HE, 802.11ax / Wi-Fi 6 and 6E (10).
    He,
    /// EHT, 802.11be / Wi-Fi 7 (11).
    Eht,
    /// A vendor (IHV) PHY type or a value newer than this list.
    Other(i32),
}

impl Phy {
    /// Maps a raw `DOT11_PHY_TYPE`.
    pub fn from_raw(v: i32) -> Phy {
        match v {
            0 => Phy::Unknown,
            1 => Phy::Fhss,
            2 => Phy::Dsss,
            3 => Phy::IrBaseband,
            4 => Phy::Ofdm,
            5 => Phy::HrDsss,
            6 => Phy::Erp,
            7 => Phy::Ht,
            8 => Phy::Vht,
            9 => Phy::Dmg,
            10 => Phy::He,
            11 => Phy::Eht,
            other => Phy::Other(other),
        }
    }

    /// The raw `DOT11_PHY_TYPE` value (inverse of [`Phy::from_raw`]).
    pub fn raw(self) -> i32 {
        match self {
            Phy::Unknown => 0,
            Phy::Fhss => 1,
            Phy::Dsss => 2,
            Phy::IrBaseband => 3,
            Phy::Ofdm => 4,
            Phy::HrDsss => 5,
            Phy::Erp => 6,
            Phy::Ht => 7,
            Phy::Vht => 8,
            Phy::Dmg => 9,
            Phy::He => 10,
            Phy::Eht => 11,
            Phy::Other(v) => v,
        }
    }

    /// The standard's name ("802.11ax", ...), "unknown" or "other".
    pub fn label(self) -> &'static str {
        match self {
            Phy::Unknown => "unknown",
            Phy::Fhss => "802.11 FHSS",
            Phy::Dsss => "802.11 DSSS",
            Phy::IrBaseband => "802.11 IR",
            Phy::Ofdm => "802.11a",
            Phy::HrDsss => "802.11b",
            Phy::Erp => "802.11g",
            Phy::Ht => "802.11n",
            Phy::Vht => "802.11ac",
            Phy::Dmg => "802.11ad",
            Phy::He => "802.11ax",
            Phy::Eht => "802.11be",
            Phy::Other(_) => "other",
        }
    }
}

/// BSS type (`DOT11_BSS_TYPE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BssType {
    /// An access point (1).
    Infrastructure,
    /// Ad hoc / IBSS (2).
    Independent,
    /// "Any" (3); not expected in a list entry.
    Any,
    /// Any other value.
    Other(i32),
}

impl BssType {
    /// Maps a raw `DOT11_BSS_TYPE`.
    pub fn from_raw(v: i32) -> BssType {
        match v {
            1 => BssType::Infrastructure,
            2 => BssType::Independent,
            3 => BssType::Any,
            other => BssType::Other(other),
        }
    }
}

/// A Wi-Fi interface (`WLAN_INTERFACE_INFO`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    /// The interface GUID (the key for every other call).
    pub guid: Guid,
    /// The adapter description ("... Wireless ...").
    pub description: String,
    /// Connection state.
    pub state: InterfaceState,
}

/// Whether an interface might use the 6 GHz band.
///
/// This is a **hint**: the Native Wi-Fi API reports PHY types, not bands.
/// 6 GHz requires 802.11ax (HE) or later, so an adapter without HE or EHT
/// certainly cannot use it ([`SixGhzHint::No`]); one with HE may or may
/// not (Wi-Fi 6 vs 6E, driver, regulatory domain), which is all
/// [`SixGhzHint::Possible`] says. A 6 GHz BSS in the list settles it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SixGhzHint {
    /// No HE/EHT PHY: 6 GHz is not supported.
    No,
    /// HE or EHT present: 6 GHz may be supported.
    Possible,
}

/// What an interface can do (`WLAN_INTERFACE_CAPABILITY`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capability {
    /// `WLAN_INTERFACE_TYPE`: 0 emulated 802.11, 1 native 802.11.
    pub interface_type: i32,
    /// Whether the interface supports 802.11d (regulatory domains).
    pub dot11d_supported: bool,
    /// The supported PHY types, in the driver's order.
    pub phy_types: Vec<Phy>,
    /// 6 GHz hint derived from `phy_types` (see [`SixGhzHint`]).
    pub six_ghz: SixGhzHint,
}

impl Capability {
    /// The [`SixGhzHint`] for a PHY list.
    pub fn six_ghz_hint(phys: &[Phy]) -> SixGhzHint {
        if phys.iter().any(|p| matches!(p, Phy::He | Phy::Eht)) {
            SixGhzHint::Possible
        } else {
            SixGhzHint::No
        }
    }
}

/// One `WLAN_BSS_ENTRY`, copied out of the list Windows returned.
///
/// All values are as the driver reported them; nothing is interpreted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawBss {
    /// The BSSID (MAC address of the AP's radio interface).
    pub bssid: [u8; 6],
    /// SSID bytes (`uSSIDLength` clamped to 32). Empty for a hidden SSID
    /// (some APs send zero bytes instead; both are kept as they are).
    pub ssid: Vec<u8>,
    /// BSS type.
    pub bss_type: BssType,
    /// PHY type the driver attributes to the BSS.
    pub phy_type: Phy,
    /// `uPhyId`: index into the interface's PHY list.
    pub phy_id: u32,
    /// Received signal strength, dBm (`lRssi`).
    pub rssi_dbm: i32,
    /// Link quality 0–100 (`uLinkQuality`).
    pub link_quality: u32,
    /// Whether the channel is valid in the adapter's regulatory domain.
    pub in_reg_domain: bool,
    /// Beacon interval in TU (1024 µs).
    pub beacon_period: u16,
    /// The AP's TSF timestamp from the last beacon or probe response.
    pub timestamp: u64,
    /// Host time (FILETIME ticks) when the beacon or probe response was
    /// received.
    pub host_timestamp: u64,
    /// The Capability Information field (ESS, privacy, short preamble, ...).
    pub capability: u16,
    /// Center frequency of the channel the frame was received on, kHz.
    pub center_khz: u32,
    /// Supported rates (`wlanRateSet`): each value is in units of
    /// 500 kbit/s in its low 15 bits; bit 15 marks a basic rate.
    pub rates: Vec<u16>,
    /// The raw Information Elements of the frame. Empty when the driver
    /// passed none or when they were out of bounds (see
    /// [`RawBss::ie_out_of_bounds`]).
    pub ie: Vec<u8>,
    /// Whether the entry's `ulIeOffset`/`ulIeSize` pointed outside the
    /// list allocation; the IEs were then dropped.
    pub ie_out_of_bounds: bool,
}

/// The connected network (`WLAN_CONNECTION_ATTRIBUTES`). The profile
/// name is not copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    /// Interface state.
    pub state: InterfaceState,
    /// SSID bytes (length clamped to 32).
    pub ssid: Vec<u8>,
    /// BSSID of the AP the interface is associated with.
    pub bssid: [u8; 6],
    /// BSS type.
    pub bss_type: BssType,
    /// PHY type of the association.
    pub phy: Phy,
    /// Signal quality 0–100.
    pub signal_quality: u32,
    /// Receive rate, kbit/s.
    pub rx_rate_kbps: u32,
    /// Transmit rate, kbit/s.
    pub tx_rate_kbps: u32,
    /// Whether security is enabled.
    pub security_enabled: bool,
    /// Whether 802.1X is enabled.
    pub onex_enabled: bool,
    /// `DOT11_AUTH_ALGORITHM` code (see [`auth_algorithm_name`]).
    pub auth_algorithm: i32,
    /// `DOT11_CIPHER_ALGORITHM` code (see [`cipher_algorithm_name`]).
    pub cipher_algorithm: i32,
}

/// Name of a `DOT11_AUTH_ALGORITHM` code ("WPA2-Personal", ...).
pub fn auth_algorithm_name(code: i32) -> &'static str {
    match code {
        1 => "Open",
        2 => "Shared key (WEP)",
        3 => "WPA-Enterprise",
        4 => "WPA-Personal",
        5 => "WPA-None",
        6 => "WPA2-Enterprise",
        7 => "WPA2-Personal",
        8 => "WPA3-Enterprise 192-bit",
        9 => "WPA3-Personal",
        10 => "OWE",
        11 => "WPA3-Enterprise",
        _ => "other",
    }
}

/// Name of a `DOT11_CIPHER_ALGORITHM` code ("CCMP", ...).
pub fn cipher_algorithm_name(code: i32) -> &'static str {
    match code {
        0 => "None",
        1 => "WEP-40",
        2 => "TKIP",
        4 => "CCMP",
        5 => "WEP-104",
        6 => "BIP",
        8 => "GCMP",
        9 => "GCMP-256",
        10 => "CCMP-256",
        11 => "BIP-GMAC-128",
        12 => "BIP-GMAC-256",
        13 => "BIP-CMAC-256",
        256 => "Use group",
        257 => "WEP",
        _ => "other",
    }
}

// ---------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------

/// What an ACM notification says (`WLAN_NOTIFICATION_ACM` codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EventKind {
    /// `scan_complete` (7): a requested or background scan finished.
    ScanComplete,
    /// `scan_fail` (8) with its `WLAN_REASON_CODE` (0 when the
    /// notification carried none).
    ScanFail {
        /// The `WLAN_REASON_CODE`.
        reason: u32,
    },
    /// `scan_list_refresh` (26): the cached BSS list changed.
    ScanListRefresh,
    /// `connection_start` (9).
    ConnectionStart,
    /// `connection_complete` (10).
    ConnectionComplete,
    /// `connection_attempt_fail` (11).
    ConnectionAttemptFail,
    /// `disconnecting` (20).
    Disconnecting,
    /// `disconnected` (21).
    Disconnected,
    /// `interface_arrival` (13): a Wi-Fi adapter appeared.
    InterfaceArrival,
    /// `interface_removal` (14): the adapter is gone.
    InterfaceRemoval,
    /// `network_available` (19).
    NetworkAvailable,
    /// `network_not_available` (18).
    NetworkNotAvailable,
    /// Any other ACM code.
    Other(u32),
}

impl EventKind {
    /// Maps an ACM notification code; `reason` is the first DWORD of the
    /// payload when it has one (used by `scan_fail`).
    pub fn from_acm(code: u32, reason: Option<u32>) -> EventKind {
        match code {
            7 => EventKind::ScanComplete,
            8 => EventKind::ScanFail {
                reason: reason.unwrap_or(0),
            },
            26 => EventKind::ScanListRefresh,
            9 => EventKind::ConnectionStart,
            10 => EventKind::ConnectionComplete,
            11 => EventKind::ConnectionAttemptFail,
            20 => EventKind::Disconnecting,
            21 => EventKind::Disconnected,
            13 => EventKind::InterfaceArrival,
            14 => EventKind::InterfaceRemoval,
            19 => EventKind::NetworkAvailable,
            18 => EventKind::NetworkNotAvailable,
            other => EventKind::Other(other),
        }
    }
}

/// One notification from the WLAN service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WlanEvent {
    /// When the callback ran (taken first thing in the callback).
    pub at: Instant,
    /// The interface the notification is about.
    pub iface: Guid,
    /// What happened.
    pub kind: EventKind,
}

// ---------------------------------------------------------------------
// Location consent
// ---------------------------------------------------------------------

/// Whether Windows lets this process read Wi-Fi data (SPEC.md §1.2,
/// "Location consent").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Consent {
    /// A gated call succeeded (also the case on Windows versions without
    /// the gate).
    Granted,
    /// A gated call returned `ERROR_ACCESS_DENIED`: location services are
    /// off, or desktop apps may not use location.
    Denied,
    /// The check failed for another reason (no adapter, service stopped,
    /// adapter off) or the target is not Windows.
    Unknown,
}

impl Consent {
    /// Consent from the result of a gated call.
    pub fn from_result<T>(r: &io::Result<T>) -> Consent {
        match r {
            Ok(_) => Consent::Granted,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Consent::Denied,
            Err(_) => Consent::Unknown,
        }
    }
}

/// Checks location consent with a cheap gated read: the BSS list of
/// `iface` (fetched and freed, not copied). See [`Consent`].
pub fn consent_state(client: &Client, iface: Guid) -> Consent {
    Consent::from_result(&client.bss_list_probe(iface))
}

/// The Settings page where the user turns on location for desktop apps.
pub const LOCATION_SETTINGS_URI: &str = "ms-settings:privacy-location";

/// Opens Settings > Privacy & security > Location
/// ([`LOCATION_SETTINGS_URI`]). It only shows the page; nothing is
/// changed.
pub fn open_location_settings() -> io::Result<()> {
    crate::shell::open_settings_page(LOCATION_SETTINGS_URI)
}

/// Win32 `ERROR_NOT_FOUND`: the interface GUID is unknown.
const ERROR_NOT_FOUND: i32 = 1168;

/// Whether `e` says that the interface does not exist (any more): Win32
/// `ERROR_NOT_FOUND`, which every per-interface call returns for an
/// unknown GUID (measured), e.g. after the adapter was removed or
/// disabled. The kind of such an error is not [`io::ErrorKind::NotFound`]
/// (std leaves this code uncategorized), hence this check.
pub fn is_interface_gone(e: &io::Error) -> bool {
    e.raw_os_error() == Some(ERROR_NOT_FOUND)
}

// ---------------------------------------------------------------------
// The BSS list layout (portable)
// ---------------------------------------------------------------------

/// Size of the `WLAN_BSS_LIST` header (`dwTotalSize`, `dwNumberOfItems`)
/// before the first entry.
pub const BSS_LIST_HEADER: usize = 8;
/// Size of one `WLAN_BSS_ENTRY` (x64 and x86 alike: the struct holds
/// 64-bit timestamps and no pointers).
pub const BSS_ENTRY_SIZE: usize = 360;

/// Field offsets inside a `WLAN_BSS_ENTRY` (checked against windows-sys
/// at compile time on Windows).
mod off {
    pub const SSID_LEN: usize = 0;
    pub const SSID: usize = 4;
    pub const PHY_ID: usize = 36;
    pub const BSSID: usize = 40;
    pub const BSS_TYPE: usize = 48;
    pub const PHY_TYPE: usize = 52;
    pub const RSSI: usize = 56;
    pub const LINK_QUALITY: usize = 60;
    pub const IN_REG_DOMAIN: usize = 64;
    pub const BEACON_PERIOD: usize = 66;
    pub const TIMESTAMP: usize = 72;
    pub const HOST_TIMESTAMP: usize = 80;
    pub const CAPABILITY: usize = 88;
    pub const CENTER_FREQ: usize = 92;
    pub const RATE_LEN: usize = 96;
    pub const RATES: usize = 100;
    pub const IE_OFFSET: usize = 352;
    pub const IE_SIZE: usize = 356;
}

/// Largest rate set (`WLAN_RATE_SET::usRateSet`).
const MAX_RATES: usize = 126;
/// Largest SSID.
const MAX_SSID: usize = 32;
/// Most entries [`parse_bss_list`] copies from one list. Windows lists
/// what the adapter heard; a beacon flood must not turn one read into an
/// unbounded copy (the model caps its set further).
pub const MAX_LIST_ENTRIES: usize = 4096;
/// Most IE bytes copied per entry. A management frame body is a few KiB
/// at most; with [`MAX_LIST_ENTRIES`] this bounds one copy to 64 MiB
/// whatever the offsets and sizes in the list say.
pub const MAX_IE_BYTES: usize = 16 * 1024;

fn rd_bytes<const N: usize>(buf: &[u8], at: usize) -> Option<[u8; N]> {
    buf.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn rd_u16(buf: &[u8], at: usize) -> Option<u16> {
    rd_bytes(buf, at).map(u16::from_le_bytes)
}

fn rd_u32(buf: &[u8], at: usize) -> Option<u32> {
    rd_bytes(buf, at).map(u32::from_le_bytes)
}

fn rd_i32(buf: &[u8], at: usize) -> Option<i32> {
    rd_bytes(buf, at).map(i32::from_le_bytes)
}

fn rd_u64(buf: &[u8], at: usize) -> Option<u64> {
    rd_bytes(buf, at).map(u64::from_le_bytes)
}

/// Parses a `WLAN_BSS_LIST` as Windows lays it out in memory (little
/// endian): the 8-byte header, `dwNumberOfItems` entries of
/// [`BSS_ENTRY_SIZE`] bytes, and the IE blobs each entry points at with
/// `ulIeOffset` (relative to the entry) and `ulIeSize`.
///
/// `buf` is the whole allocation, `dwTotalSize` bytes; the header's own
/// `dwTotalSize` is ignored in favour of `buf.len()`. Entries that do not
/// fit in `buf` are dropped, and at most [`MAX_LIST_ENTRIES`] are read;
/// an IE range that does not lie inside `buf` gives an empty `ie` with
/// [`RawBss::ie_out_of_bounds`] set, and an IE blob longer than
/// [`MAX_IE_BYTES`] is cut to that length (the element parser treats the
/// cut like any truncated blob). Never panics; the work and the copy are
/// linear in `buf.len()` and bounded by the two caps.
pub fn parse_bss_list(buf: &[u8]) -> Vec<RawBss> {
    let Some(count) = rd_u32(buf, 4) else {
        return Vec::new();
    };
    let fits = buf.len().saturating_sub(BSS_LIST_HEADER) / BSS_ENTRY_SIZE;
    let count = (count as usize).min(fits).min(MAX_LIST_ENTRIES);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let start = BSS_LIST_HEADER + i * BSS_ENTRY_SIZE;
        if let Some(e) = parse_entry(buf, start) {
            out.push(e);
        }
    }
    out
}

/// One entry at `start` (its [`BSS_ENTRY_SIZE`] bytes are inside `buf`).
fn parse_entry(buf: &[u8], start: usize) -> Option<RawBss> {
    let entry = buf.get(start..start.checked_add(BSS_ENTRY_SIZE)?)?;
    let ssid_len = (rd_u32(entry, off::SSID_LEN)? as usize).min(MAX_SSID);
    let ssid = entry.get(off::SSID..off::SSID + ssid_len)?.to_vec();
    let rate_bytes = rd_u32(entry, off::RATE_LEN)? as usize;
    let rate_count = (rate_bytes / 2).min(MAX_RATES);
    let rates = (0..rate_count)
        .filter_map(|k| rd_u16(entry, off::RATES + 2 * k))
        .collect();
    let ie_off = rd_u32(entry, off::IE_OFFSET)? as usize;
    let ie_size = rd_u32(entry, off::IE_SIZE)? as usize;
    let (ie, ie_out_of_bounds) = if ie_size == 0 {
        (Vec::new(), false)
    } else {
        let range = start
            .checked_add(ie_off)
            .and_then(|lo| Some(lo..lo.checked_add(ie_size)?));
        match range.and_then(|r| buf.get(r)) {
            Some(blob) => (blob.get(..MAX_IE_BYTES).unwrap_or(blob).to_vec(), false),
            None => (Vec::new(), true),
        }
    };
    Some(RawBss {
        bssid: rd_bytes(entry, off::BSSID)?,
        ssid,
        bss_type: BssType::from_raw(rd_i32(entry, off::BSS_TYPE)?),
        phy_type: Phy::from_raw(rd_i32(entry, off::PHY_TYPE)?),
        phy_id: rd_u32(entry, off::PHY_ID)?,
        rssi_dbm: rd_i32(entry, off::RSSI)?,
        link_quality: rd_u32(entry, off::LINK_QUALITY)?,
        in_reg_domain: *entry.get(off::IN_REG_DOMAIN)? != 0,
        beacon_period: rd_u16(entry, off::BEACON_PERIOD)?,
        timestamp: rd_u64(entry, off::TIMESTAMP)?,
        host_timestamp: rd_u64(entry, off::HOST_TIMESTAMP)?,
        capability: rd_u16(entry, off::CAPABILITY)?,
        center_khz: rd_u32(entry, off::CENTER_FREQ)?,
        rates,
        ie,
        ie_out_of_bounds,
    })
}

// ---------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------

/// An open WLAN client handle (`WlanOpenHandle`, client version 2),
/// optionally registered for ACM notifications.
///
/// **Notifications.** With [`Client::open_with_events`] the WLAN service
/// calls back on threads of its own thread pool, possibly several at
/// once; the callback only maps the code and sends a [`WlanEvent`] (a
/// closed receiver is ignored). The callback context (the boxed
/// `Sender`) stays alive until the registration is gone: drop first
/// unregisters (`WLAN_NOTIFICATION_SOURCE_NONE`, which is documented to
/// wait for a callback in progress), then closes the handle (documented
/// to wait likewise), and only then frees the context. If both calls fail the context is leaked rather
/// than freed under a possible callback. Never drop a `Client` from
/// inside its own callback (the callback cannot reach it anyway).
///
/// The handle is not tied to a thread: `Client` is `Send` and `Sync`.
pub struct Client {
    #[cfg(windows)]
    handle: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(windows)]
    events: *mut Sender<WlanEvent>,
    negotiated_version: u32,
}

// SAFETY: a WLAN client handle may be used from any thread, and the
// event context is only touched by the callback (through a shared
// reference to a `Sender`, which is `Sync`) and by `Drop`.
#[cfg(windows)]
unsafe impl Send for Client {}
// SAFETY: as above; every method takes `&self` and the WLAN API is
// thread-safe for one handle.
#[cfg(windows)]
unsafe impl Sync for Client {}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("negotiated_version", &self.negotiated_version)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Opens a client handle without notifications.
    pub fn open() -> io::Result<Client> {
        #[cfg(windows)]
        return imp::open(None);
        #[cfg(not(windows))]
        Err(crate::unsupported())
    }

    /// Opens a client handle and registers for ACM notifications, which
    /// arrive on `tx` (see the type docs).
    pub fn open_with_events(tx: Sender<WlanEvent>) -> io::Result<Client> {
        #[cfg(windows)]
        return imp::open(Some(tx));
        #[cfg(not(windows))]
        {
            let _ = tx;
            Err(crate::unsupported())
        }
    }

    /// The WLAN API version the service negotiated (2 on Windows 10/11).
    pub fn negotiated_version(&self) -> u32 {
        self.negotiated_version
    }

    /// The Wi-Fi interfaces (`WlanEnumInterfaces`).
    pub fn interfaces(&self) -> io::Result<Vec<Interface>> {
        #[cfg(windows)]
        return imp::interfaces(self);
        #[cfg(not(windows))]
        Err(crate::unsupported())
    }

    /// The capability of one interface (`WlanGetInterfaceCapability`).
    pub fn capability(&self, iface: Guid) -> io::Result<Capability> {
        #[cfg(windows)]
        return imp::capability(self, iface);
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }

    /// Asks for a fresh scan (`WlanScan`, all SSIDs, no IE data). Returns
    /// at once; the result is announced by a notification. Windows may
    /// throttle or refuse frequent requests.
    pub fn scan(&self, iface: Guid) -> io::Result<()> {
        #[cfg(windows)]
        return imp::scan(self, iface);
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }

    /// The BSS list Windows currently holds for `iface`
    /// (`WlanGetNetworkBssList`, any SSID, any BSS type), copied into
    /// owned values (see [`parse_bss_list`]).
    pub fn bss_list(&self, iface: Guid) -> io::Result<Vec<RawBss>> {
        #[cfg(windows)]
        return imp::bss_list(self, iface, true);
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }

    /// The gated call of [`consent_state`]: fetches and frees the list.
    fn bss_list_probe(&self, iface: Guid) -> io::Result<()> {
        #[cfg(windows)]
        return imp::bss_list(self, iface, false).map(drop);
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }

    /// The connected network, `None` when the interface is not connected
    /// (`WlanQueryInterface(wlan_intf_opcode_current_connection)`:
    /// `ERROR_INVALID_STATE` or `ERROR_NOT_SUPPORTED`). An interface that
    /// is gone is an error (see [`is_interface_gone`]), as is a denied
    /// location consent ([`io::ErrorKind::PermissionDenied`]).
    pub fn current_connection(&self, iface: Guid) -> io::Result<Option<Connection>> {
        #[cfg(windows)]
        return imp::current_connection(self, iface);
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }

    /// RSSI of the current connection in dBm (`wlan_intf_opcode_rssi`);
    /// `None` when not connected or not supported by the driver
    /// (`ERROR_INVALID_STATE`, `ERROR_NOT_SUPPORTED`,
    /// `ERROR_INVALID_PARAMETER`).
    pub fn rssi(&self, iface: Guid) -> io::Result<Option<i32>> {
        #[cfg(windows)]
        return imp::query_u32(self, iface, imp::OPCODE_RSSI).map(|v| v.map(|v| v as i32));
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }

    /// Channel number of the current connection
    /// (`wlan_intf_opcode_channel_number`); `None` when not connected or
    /// not supported (the same codes as [`Client::rssi`]).
    pub fn channel(&self, iface: Guid) -> io::Result<Option<u32>> {
        #[cfg(windows)]
        return imp::query_u32(self, iface, imp::OPCODE_CHANNEL);
        #[cfg(not(windows))]
        {
            let _ = iface;
            Err(crate::unsupported())
        }
    }
}

#[cfg(windows)]
impl Drop for Client {
    fn drop(&mut self) {
        imp::close(self);
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::io;
    use std::ptr;
    use std::sync::mpsc::Sender;
    use std::time::Instant;

    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_PARAMETER, ERROR_INVALID_STATE, ERROR_NOT_SUPPORTED, HANDLE,
    };
    use windows_sys::Win32::NetworkManagement::WiFi::{
        L2_NOTIFICATION_DATA, WLAN_BSS_ENTRY, WLAN_BSS_LIST, WLAN_CONNECTION_ATTRIBUTES,
        WLAN_INTERFACE_CAPABILITY, WLAN_INTERFACE_INFO, WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE,
        WLAN_NOTIFICATION_SOURCE_ACM, WLAN_NOTIFICATION_SOURCE_NONE, WlanCloseHandle,
        WlanEnumInterfaces, WlanFreeMemory, WlanGetInterfaceCapability, WlanGetNetworkBssList,
        WlanOpenHandle, WlanQueryInterface, WlanRegisterNotification, WlanScan, dot11_BSS_type_any,
        wlan_intf_opcode_channel_number, wlan_intf_opcode_current_connection,
        wlan_intf_opcode_rssi,
    };
    use windows_sys::core::GUID;

    use super::{
        BSS_ENTRY_SIZE, BSS_LIST_HEADER, BssType, Capability, Client, Connection, EventKind, Guid,
        Interface, InterfaceState, MAX_SSID, Phy, RawBss, WlanEvent, off, parse_bss_list,
    };
    use crate::sys::win32_error;

    pub(super) const OPCODE_RSSI: WLAN_INTF_OPCODE = wlan_intf_opcode_rssi;
    pub(super) const OPCODE_CHANNEL: WLAN_INTF_OPCODE = wlan_intf_opcode_channel_number;

    /// Upper bound for a BSS list allocation we are willing to read
    /// (thousands of entries with full IEs stay far below it).
    const MAX_LIST_BYTES: usize = 64 << 20;
    /// Most interfaces read from `WlanEnumInterfaces`.
    const MAX_INTERFACES: usize = 64;

    // The portable parser's layout must match the Windows struct.
    const _: () = {
        use std::mem::offset_of;
        assert!(size_of::<WLAN_BSS_ENTRY>() == BSS_ENTRY_SIZE);
        assert!(offset_of!(WLAN_BSS_LIST, wlanBssEntries) == BSS_LIST_HEADER);
        assert!(offset_of!(WLAN_BSS_ENTRY, dot11Ssid) == off::SSID_LEN);
        assert!(offset_of!(WLAN_BSS_ENTRY, uPhyId) == off::PHY_ID);
        assert!(offset_of!(WLAN_BSS_ENTRY, dot11Bssid) == off::BSSID);
        assert!(offset_of!(WLAN_BSS_ENTRY, dot11BssType) == off::BSS_TYPE);
        assert!(offset_of!(WLAN_BSS_ENTRY, dot11BssPhyType) == off::PHY_TYPE);
        assert!(offset_of!(WLAN_BSS_ENTRY, lRssi) == off::RSSI);
        assert!(offset_of!(WLAN_BSS_ENTRY, uLinkQuality) == off::LINK_QUALITY);
        assert!(offset_of!(WLAN_BSS_ENTRY, bInRegDomain) == off::IN_REG_DOMAIN);
        assert!(offset_of!(WLAN_BSS_ENTRY, usBeaconPeriod) == off::BEACON_PERIOD);
        assert!(offset_of!(WLAN_BSS_ENTRY, ullTimestamp) == off::TIMESTAMP);
        assert!(offset_of!(WLAN_BSS_ENTRY, ullHostTimestamp) == off::HOST_TIMESTAMP);
        assert!(offset_of!(WLAN_BSS_ENTRY, usCapabilityInformation) == off::CAPABILITY);
        assert!(offset_of!(WLAN_BSS_ENTRY, ulChCenterFrequency) == off::CENTER_FREQ);
        assert!(offset_of!(WLAN_BSS_ENTRY, wlanRateSet) == off::RATE_LEN);
        assert!(offset_of!(WLAN_BSS_ENTRY, ulIeOffset) == off::IE_OFFSET);
        assert!(offset_of!(WLAN_BSS_ENTRY, ulIeSize) == off::IE_SIZE);
    };

    /// Memory returned by a Wlan* call, freed with `WlanFreeMemory`.
    struct WlanMem(*mut c_void);

    impl Drop for WlanMem {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the pointer came from a Wlan* call and is freed
                // exactly once.
                unsafe { WlanFreeMemory(self.0) };
            }
        }
    }

    fn check(rc: u32) -> io::Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            Err(win32_error(rc))
        }
    }

    fn to_win_guid(g: Guid) -> GUID {
        let (data1, data2, data3, data4) = g.fields();
        GUID {
            data1,
            data2,
            data3,
            data4,
        }
    }

    fn from_win_guid(g: &GUID) -> Guid {
        Guid::from_fields(g.data1, g.data2, g.data3, g.data4)
    }

    /// The UTF-16 text before the first NUL of a fixed buffer.
    fn wide_until_nul(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(buf.get(..end).unwrap_or_default())
    }

    pub(super) fn open(events: Option<Sender<WlanEvent>>) -> io::Result<Client> {
        let mut version = 0u32;
        let mut handle: HANDLE = ptr::null_mut();
        // SAFETY: both out-pointers point at live locals.
        check(unsafe { WlanOpenHandle(2, ptr::null(), &mut version, &mut handle) })?;
        let mut client = Client {
            handle,
            events: ptr::null_mut(),
            negotiated_version: version,
        };
        if let Some(tx) = events {
            let ctx = Box::into_raw(Box::new(tx));
            // Owned by `client` from here on: Drop frees it after the
            // registration is gone (also when registering fails below).
            client.events = ctx;
            // SAFETY: `callback` matches WLAN_NOTIFICATION_CALLBACK; `ctx`
            // stays valid until Drop has unregistered and closed the
            // handle.
            check(unsafe {
                WlanRegisterNotification(
                    client.handle,
                    WLAN_NOTIFICATION_SOURCE_ACM,
                    0,
                    Some(callback),
                    ctx.cast::<c_void>(),
                    ptr::null(),
                    ptr::null_mut(),
                )
            })?;
        }
        Ok(client)
    }

    pub(super) fn close(client: &mut Client) {
        let mut released = false;
        if !client.events.is_null() {
            // SAFETY: valid handle; NONE removes our registration, and
            // the call waits for a callback in progress before it returns
            // (documented for WlanRegisterNotification).
            let rc = unsafe {
                WlanRegisterNotification(
                    client.handle,
                    WLAN_NOTIFICATION_SOURCE_NONE,
                    0,
                    None,
                    ptr::null(),
                    ptr::null(),
                    ptr::null_mut(),
                )
            };
            released = rc == 0;
        }
        // SAFETY: the handle is ours and closed exactly once; this waits
        // for a callback in progress.
        let rc = unsafe { WlanCloseHandle(client.handle, ptr::null()) };
        released |= rc == 0;
        if !client.events.is_null() && released {
            // SAFETY: from Box::into_raw in `open`; no callback can run
            // any more (unregistered and/or handle closed).
            drop(unsafe { Box::from_raw(client.events) });
        }
        client.events = ptr::null_mut();
    }

    /// The notification callback (runs on a WLAN service thread pool
    /// thread, possibly on several at once). Maps the code and sends;
    /// nothing else: no lock, no allocation beyond the channel's, no
    /// blocking (the channel is unbounded; the backend's forwarding thread
    /// drains it into a bounded queue).
    ///
    /// No panic may cross this FFI boundary. Nothing in the body panics
    /// (a `match`, field copies, `Instant::now` and `Sender::send`, whose
    /// error is ignored); `catch_unwind` makes that hold even if it
    /// changes. (The release build aborts on panic anyway, and since Rust
    /// 1.81 unwinding out of an `extern "system"` function aborts too:
    /// this only keeps a debug or test process alive.)
    unsafe extern "system" fn callback(data: *mut L2_NOTIFICATION_DATA, ctx: *mut c_void) {
        let at = Instant::now();
        if data.is_null() || ctx.is_null() {
            return;
        }
        // SAFETY: the service passes a notification that is valid for the
        // duration of the call; it is copied out unaligned, so the
        // pointer's alignment does not matter.
        let n = unsafe { ptr::read_unaligned(data) };
        if n.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
            return;
        }
        let reason = if n.dwDataSize >= 4 && !n.pData.is_null() {
            // SAFETY: `pData` points to `dwDataSize` (≥ 4) readable bytes
            // for the duration of the call; read unaligned.
            Some(unsafe { ptr::read_unaligned(n.pData.cast::<u32>()) })
        } else {
            None
        };
        // SAFETY: `ctx` is the `Box<Sender<WlanEvent>>` registered in
        // `open`. `close` frees it only after `WlanRegisterNotification
        // (NONE)` or `WlanCloseHandle` returned, and both wait for a
        // callback in progress, so it is alive here. `Sender` is `Sync`,
        // so concurrent callbacks may share it.
        let tx = unsafe { &*ctx.cast::<Sender<WlanEvent>>() };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let event = WlanEvent {
                at,
                iface: from_win_guid(&n.InterfaceGuid),
                kind: EventKind::from_acm(n.NotificationCode, reason),
            };
            let _ = tx.send(event);
        }));
    }

    pub(super) fn interfaces(c: &Client) -> io::Result<Vec<Interface>> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = ptr::null_mut();
        // SAFETY: valid handle and out-pointer.
        check(unsafe { WlanEnumInterfaces(c.handle, ptr::null(), &mut list) })?;
        let _mem = WlanMem(list.cast());
        if list.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: on success `list` points to a WLAN_INTERFACE_INFO_LIST
        // allocated by the service, readable until `_mem` frees it; the
        // field is read through a raw place (no reference) and unaligned.
        let count = unsafe { ptr::addr_of!((*list).dwNumberOfItems).read_unaligned() } as usize;
        // SAFETY: as above; `addr_of!` only computes the address of the
        // variable-length array that follows the header.
        let first = unsafe { ptr::addr_of!((*list).InterfaceInfo) }.cast::<WLAN_INTERFACE_INFO>();
        // The structure has no size field: the API contract is that it
        // holds `dwNumberOfItems` entries. A machine has a handful of
        // Wi-Fi interfaces; more than MAX_INTERFACES is treated as a
        // broken reply and read no further.
        let count = count.min(MAX_INTERFACES);
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            // SAFETY: the list holds `dwNumberOfItems` ≥ `count` entries
            // (API contract, see above); copied out unaligned.
            let info = unsafe { ptr::read_unaligned(first.add(i)) };
            out.push(Interface {
                guid: from_win_guid(&info.InterfaceGuid),
                description: wide_until_nul(&info.strInterfaceDescription),
                state: InterfaceState::from_raw(info.isState),
            });
        }
        Ok(out)
    }

    pub(super) fn capability(c: &Client, iface: Guid) -> io::Result<Capability> {
        let guid = to_win_guid(iface);
        let mut cap: *mut WLAN_INTERFACE_CAPABILITY = ptr::null_mut();
        // SAFETY: valid handle, GUID and out-pointer.
        check(unsafe { WlanGetInterfaceCapability(c.handle, &guid, ptr::null(), &mut cap) })?;
        let _mem = WlanMem(cap.cast());
        if cap.is_null() {
            return Err(io::Error::other(
                "WlanGetInterfaceCapability returned no data",
            ));
        }
        // SAFETY: on success the service returns a whole
        // WLAN_INTERFACE_CAPABILITY (plain integers and arrays, no invalid
        // bit patterns), readable until `_mem` frees it; copied unaligned.
        let cap = unsafe { ptr::read_unaligned(cap) };
        let n = (cap.dwNumberOfSupportedPhys as usize).min(cap.dot11PhyTypes.len());
        let phy_types: Vec<Phy> = cap
            .dot11PhyTypes
            .iter()
            .take(n)
            .map(|&p| Phy::from_raw(p))
            .collect();
        Ok(Capability {
            interface_type: cap.interfaceType,
            dot11d_supported: cap.bDot11DSupported != 0,
            six_ghz: Capability::six_ghz_hint(&phy_types),
            phy_types,
        })
    }

    pub(super) fn scan(c: &Client, iface: Guid) -> io::Result<()> {
        let guid = to_win_guid(iface);
        // SAFETY: valid handle and GUID; no SSID, no IE data.
        check(unsafe { WlanScan(c.handle, &guid, ptr::null(), ptr::null(), ptr::null()) })
    }

    pub(super) fn bss_list(c: &Client, iface: Guid, copy: bool) -> io::Result<Vec<RawBss>> {
        let guid = to_win_guid(iface);
        let mut list: *mut WLAN_BSS_LIST = ptr::null_mut();
        // SAFETY: valid handle, GUID and out-pointer; NULL SSID with
        // dot11_BSS_type_any and bSecurityEnabled = FALSE lists every BSS.
        check(unsafe {
            WlanGetNetworkBssList(
                c.handle,
                &guid,
                ptr::null(),
                dot11_BSS_type_any,
                0,
                ptr::null(),
                &mut list,
            )
        })?;
        let _mem = WlanMem(list.cast());
        if list.is_null() || !copy {
            return Ok(Vec::new());
        }
        // SAFETY: on success `list` points to a WLAN_BSS_LIST allocated by
        // the service, readable until `_mem` frees it; the header field is
        // read through a raw place, unaligned.
        let total = unsafe { ptr::addr_of!((*list).dwTotalSize).read_unaligned() } as usize;
        if !(BSS_LIST_HEADER..=MAX_LIST_BYTES).contains(&total) {
            return Err(io::Error::other(format!(
                "WlanGetNetworkBssList: implausible list size {total}"
            )));
        }
        // SAFETY: `dwTotalSize` is the size of the allocation the service
        // returned (API contract), all of it initialized and readable until
        // WlanFreeMemory (`_mem`, dropped after the slice's last use); `u8`
        // has no alignment requirement; `total` ≤ 64 MiB < isize::MAX.
        // Everything inside is parsed by the bounds-checked portable
        // `parse_bss_list`, which also checks every entry and IE range
        // against `total`.
        let bytes = unsafe { std::slice::from_raw_parts(list.cast::<u8>(), total) };
        Ok(parse_bss_list(bytes))
    }

    /// Win32 codes that mean "no value now" for the connection queries:
    /// not connected (`ERROR_INVALID_STATE`, measured on a disconnected
    /// interface) or the driver does not answer the opcode.
    const ABSENT_CONNECTION: &[u32] = &[ERROR_INVALID_STATE, ERROR_NOT_SUPPORTED];
    /// As [`ABSENT_CONNECTION`], plus `ERROR_INVALID_PARAMETER`, which some
    /// drivers return for the optional `rssi` / `channel_number` opcodes.
    const ABSENT_OPTIONAL: &[u32] = &[
        ERROR_INVALID_STATE,
        ERROR_NOT_SUPPORTED,
        ERROR_INVALID_PARAMETER,
    ];

    /// `WlanQueryInterface` for `opcode`: `Ok(None)` for the codes in
    /// `absent`, the memory otherwise. Any other error (an unknown
    /// interface is `ERROR_NOT_FOUND`, a denied consent
    /// `ERROR_ACCESS_DENIED`) is returned.
    fn query(
        c: &Client,
        iface: Guid,
        opcode: WLAN_INTF_OPCODE,
        absent: &[u32],
    ) -> io::Result<Option<(WlanMem, usize)>> {
        let guid = to_win_guid(iface);
        let mut size = 0u32;
        let mut data: *mut c_void = ptr::null_mut();
        // SAFETY: valid handle, GUID and out-pointers; the value type
        // out-pointer is optional.
        let rc = unsafe {
            WlanQueryInterface(
                c.handle,
                &guid,
                opcode,
                ptr::null(),
                &mut size,
                &mut data,
                ptr::null_mut(),
            )
        };
        let mem = WlanMem(data);
        match rc {
            0 if !data.is_null() => Ok(Some((mem, size as usize))),
            0 => Ok(None),
            code if absent.contains(&code) => Ok(None),
            code => Err(win32_error(code)),
        }
    }

    /// A 4-byte value of an optional opcode (`rssi`, `channel_number`).
    pub(super) fn query_u32(
        c: &Client,
        iface: Guid,
        opcode: WLAN_INTF_OPCODE,
    ) -> io::Result<Option<u32>> {
        let Some((mem, size)) = query(c, iface, opcode, ABSENT_OPTIONAL)? else {
            return Ok(None);
        };
        if size < 4 {
            return Ok(None);
        }
        // SAFETY: at least 4 readable bytes.
        Ok(Some(unsafe { ptr::read_unaligned(mem.0.cast::<u32>()) }))
    }

    pub(super) fn current_connection(c: &Client, iface: Guid) -> io::Result<Option<Connection>> {
        let Some((mem, size)) = query(
            c,
            iface,
            wlan_intf_opcode_current_connection,
            ABSENT_CONNECTION,
        )?
        else {
            return Ok(None);
        };
        if size < size_of::<WLAN_CONNECTION_ATTRIBUTES>() {
            return Err(io::Error::other(format!(
                "current_connection: short data ({size} bytes)"
            )));
        }
        // SAFETY: the buffer holds a whole WLAN_CONNECTION_ATTRIBUTES (no
        // fields with invalid bit patterns).
        let a = unsafe { ptr::read_unaligned(mem.0.cast::<WLAN_CONNECTION_ATTRIBUTES>()) };
        let assoc = a.wlanAssociationAttributes;
        let ssid_len = (assoc.dot11Ssid.uSSIDLength as usize).min(MAX_SSID);
        let sec = a.wlanSecurityAttributes;
        Ok(Some(Connection {
            state: InterfaceState::from_raw(a.isState),
            ssid: assoc
                .dot11Ssid
                .ucSSID
                .get(..ssid_len)
                .unwrap_or_default()
                .to_vec(),
            bssid: assoc.dot11Bssid,
            bss_type: BssType::from_raw(assoc.dot11BssType),
            phy: Phy::from_raw(assoc.dot11PhyType),
            signal_quality: assoc.wlanSignalQuality,
            rx_rate_kbps: assoc.ulRxRate,
            tx_rate_kbps: assoc.ulTxRate,
            security_enabled: sec.bSecurityEnabled != 0,
            onex_enabled: sec.bOneXEnabled != 0,
            auth_algorithm: sec.dot11AuthAlgorithm,
            cipher_algorithm: sec.dot11CipherAlgorithm,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a synthetic `WLAN_BSS_LIST` (all values invented).
    struct ListBuilder {
        entries: Vec<[u8; BSS_ENTRY_SIZE]>,
        blobs: Vec<Vec<u8>>,
    }

    impl ListBuilder {
        fn new() -> Self {
            ListBuilder {
                entries: Vec::new(),
                blobs: Vec::new(),
            }
        }

        fn entry(
            &mut self,
            ssid: &[u8],
            ssid_len: u32,
            khz: u32,
            rssi: i32,
            rates: &[u16],
            ie: &[u8],
        ) -> usize {
            let mut e = [0u8; BSS_ENTRY_SIZE];
            let mut put = |at: usize, b: &[u8]| e[at..at + b.len()].copy_from_slice(b);
            put(off::SSID_LEN, &ssid_len.to_le_bytes());
            put(off::SSID, ssid);
            put(off::PHY_ID, &1u32.to_le_bytes());
            put(
                off::BSSID,
                &[0x02, 0x00, 0x5e, 0x10, 0x20, self.entries.len() as u8],
            );
            put(off::BSS_TYPE, &1i32.to_le_bytes());
            put(off::PHY_TYPE, &8i32.to_le_bytes());
            put(off::RSSI, &rssi.to_le_bytes());
            put(off::LINK_QUALITY, &77u32.to_le_bytes());
            put(off::IN_REG_DOMAIN, &[1]);
            put(off::BEACON_PERIOD, &100u16.to_le_bytes());
            put(off::TIMESTAMP, &0x1122_3344_5566_7788u64.to_le_bytes());
            put(off::HOST_TIMESTAMP, &0x0102_0304_0506_0708u64.to_le_bytes());
            put(off::CAPABILITY, &0x0411u16.to_le_bytes());
            put(off::CENTER_FREQ, &khz.to_le_bytes());
            put(off::RATE_LEN, &((rates.len() * 2) as u32).to_le_bytes());
            for (k, r) in rates.iter().enumerate() {
                put(off::RATES + 2 * k, &r.to_le_bytes());
            }
            self.entries.push(e);
            self.blobs.push(ie.to_vec());
            self.entries.len() - 1
        }

        /// Lays out header, entries, then blobs; fixes ulIeOffset/Size.
        fn build(&self) -> Vec<u8> {
            let n = self.entries.len();
            let mut buf = vec![0u8; BSS_LIST_HEADER + n * BSS_ENTRY_SIZE];
            buf[4..8].copy_from_slice(&(n as u32).to_le_bytes());
            for (i, (e, blob)) in self.entries.iter().zip(&self.blobs).enumerate() {
                let start = BSS_LIST_HEADER + i * BSS_ENTRY_SIZE;
                buf[start..start + BSS_ENTRY_SIZE].copy_from_slice(e);
                let ie_off = (buf.len() - start) as u32;
                buf[start + off::IE_OFFSET..start + off::IE_OFFSET + 4]
                    .copy_from_slice(&ie_off.to_le_bytes());
                buf[start + off::IE_SIZE..start + off::IE_SIZE + 4]
                    .copy_from_slice(&(blob.len() as u32).to_le_bytes());
                buf.extend_from_slice(blob);
            }
            let total = buf.len() as u32;
            buf[0..4].copy_from_slice(&total.to_le_bytes());
            buf
        }
    }

    fn set_u32(buf: &mut [u8], at: usize, v: u32) {
        buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }

    #[test]
    fn parses_synthetic_entries() {
        let mut b = ListBuilder::new();
        b.entry(
            b"Example-Net",
            11,
            2_437_000,
            -48,
            &[0x82, 0x84, 0x0c],
            &[0, 3, b'a', b'b', b'c', 3, 1, 6],
        );
        b.entry(b"", 0, 5_180_000, -71, &[], &[]);
        let list = parse_bss_list(&b.build());
        assert_eq!(list.len(), 2);
        let a = &list[0];
        assert_eq!(a.ssid, b"Example-Net");
        assert_eq!(a.bssid, [0x02, 0x00, 0x5e, 0x10, 0x20, 0]);
        assert_eq!(a.bss_type, BssType::Infrastructure);
        assert_eq!(a.phy_type, Phy::Vht);
        assert_eq!(a.phy_id, 1);
        assert_eq!(a.rssi_dbm, -48);
        assert_eq!(a.link_quality, 77);
        assert!(a.in_reg_domain);
        assert_eq!(a.beacon_period, 100);
        assert_eq!(a.timestamp, 0x1122_3344_5566_7788);
        assert_eq!(a.host_timestamp, 0x0102_0304_0506_0708);
        assert_eq!(a.capability, 0x0411);
        assert_eq!(a.center_khz, 2_437_000);
        assert_eq!(a.rates, vec![0x82, 0x84, 0x0c]);
        assert_eq!(a.ie, vec![0, 3, b'a', b'b', b'c', 3, 1, 6]);
        assert!(!a.ie_out_of_bounds);
        let h = &list[1];
        assert!(h.ssid.is_empty() && h.ie.is_empty() && !h.ie_out_of_bounds);
        assert_eq!(h.center_khz, 5_180_000);
    }

    #[test]
    fn ssid_and_rate_lengths_are_clamped() {
        let mut b = ListBuilder::new();
        b.entry(&[b'x'; 32], 200, 2_412_000, -60, &[], &[]);
        let mut buf = b.build();
        // Claim 1000 bytes of rates: only 126 values exist.
        set_u32(&mut buf, BSS_LIST_HEADER + off::RATE_LEN, 1000);
        let list = parse_bss_list(&buf);
        assert_eq!(list[0].ssid.len(), 32);
        assert_eq!(list[0].rates.len(), 126);
    }

    #[test]
    fn ie_outside_the_allocation_is_dropped_and_flagged() {
        let mut b = ListBuilder::new();
        b.entry(b"a", 1, 2_412_000, -60, &[], &[1, 2, 3, 4]);
        b.entry(b"b", 1, 2_412_000, -60, &[], &[5, 6]);
        let buf = b.build();
        let e0 = BSS_LIST_HEADER;
        // One byte too long.
        let mut bad = buf.clone();
        set_u32(&mut bad, e0 + off::IE_SIZE, 4 + 2 + 1);
        let list = parse_bss_list(&bad);
        assert!(list[0].ie.is_empty() && list[0].ie_out_of_bounds);
        assert_eq!(list[1].ie, vec![5, 6]);
        // Exactly to the end is fine.
        let mut edge = buf.clone();
        set_u32(&mut edge, e0 + off::IE_SIZE, 4 + 2);
        assert_eq!(parse_bss_list(&edge)[0].ie, vec![1, 2, 3, 4, 5, 6]);
        // Offsets that overflow usize arithmetic or point far away.
        for (o, s) in [
            (u32::MAX, 4),
            (0, u32::MAX),
            (u32::MAX, u32::MAX),
            (1 << 30, 1),
        ] {
            let mut x = buf.clone();
            set_u32(&mut x, e0 + off::IE_OFFSET, o);
            set_u32(&mut x, e0 + off::IE_SIZE, s);
            let l = parse_bss_list(&x);
            assert!(l[0].ie.is_empty() && l[0].ie_out_of_bounds, "{o} {s}");
        }
    }

    #[test]
    fn short_buffers_and_bogus_counts_never_panic() {
        let mut b = ListBuilder::new();
        for i in 0..3 {
            b.entry(b"n", 1, 5_500_000, -80 + i, &[0x8c], &[0xdd, 0]);
        }
        let buf = b.build();
        for len in 0..buf.len() {
            let l = parse_bss_list(&buf[..len]);
            assert!(l.len() <= (len.saturating_sub(BSS_LIST_HEADER)) / BSS_ENTRY_SIZE);
        }
        let mut many = buf.clone();
        set_u32(&mut many, 4, u32::MAX);
        assert_eq!(parse_bss_list(&many).len(), 3);
        assert!(parse_bss_list(&[]).is_empty());
        // A cheap deterministic mutation pass over the whole buffer
        // (`AIRRING_FUZZ_SCALE` multiplies the count, as in core).
        let scale: usize = std::env::var("AIRRING_FUZZ_SCALE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..20_000 * scale {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let mut m = buf.clone();
            let at = (seed as usize) % m.len();
            m[at] = (seed >> 32) as u8;
            let cut = ((seed >> 40) as usize) % (m.len() + 1);
            let _ = parse_bss_list(&m[..cut]);
        }
    }

    #[test]
    fn entry_count_and_ie_size_are_capped() {
        // More entries than the cap, all in bounds.
        let mut b = ListBuilder::new();
        for _ in 0..MAX_LIST_ENTRIES + 3 {
            b.entry(b"f", 1, 2_412_000, -60, &[], &[]);
        }
        assert_eq!(parse_bss_list(&b.build()).len(), MAX_LIST_ENTRIES);
        // Two entries whose IE ranges both cover a large blob: each copy is
        // cut to MAX_IE_BYTES.
        let mut b = ListBuilder::new();
        b.entry(b"a", 1, 2_412_000, -60, &[], &vec![0xdd; MAX_IE_BYTES * 2]);
        b.entry(b"b", 1, 2_412_000, -60, &[], &[0, 0]);
        let mut buf = b.build();
        let second_span = (buf.len() - BSS_LIST_HEADER - BSS_ENTRY_SIZE) as u32;
        set_u32(
            &mut buf,
            BSS_LIST_HEADER + BSS_ENTRY_SIZE + off::IE_OFFSET,
            0,
        );
        set_u32(
            &mut buf,
            BSS_LIST_HEADER + BSS_ENTRY_SIZE + off::IE_SIZE,
            second_span,
        );
        let l = parse_bss_list(&buf);
        assert_eq!(l.len(), 2);
        for e in &l {
            assert_eq!(e.ie.len(), MAX_IE_BYTES);
            assert!(!e.ie_out_of_bounds);
        }
    }

    #[test]
    fn guid_round_trip() {
        let g: Guid = "{0A1B2C3D-4E5F-6071-8293-A4B5C6D7E8F9}".parse().unwrap();
        assert_eq!(g.to_string(), "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9");
        assert_eq!(g, g.to_string().parse().unwrap());
        let (d1, d2, d3, d4) = g.fields();
        assert_eq!((d1, d2, d3), (0x0a1b_2c3d, 0x4e5f, 0x6071));
        assert_eq!(d4, [0x82, 0x93, 0xa4, 0xb5, 0xc6, 0xd7, 0xe8, 0xf9]);
        assert_eq!(Guid::from_fields(d1, d2, d3, d4), g);
        for bad in [
            "",
            "{0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9",
            "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f",
            "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9a",
            "0a1b2c3d+4e5f-6071-8293-a4b5c6d7e8f9",
            "0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8fg",
            "0a1b2c3d-4e5f-6071-8293-a4b5c6d7é8f",
        ] {
            assert!(bad.parse::<Guid>().is_err(), "{bad}");
        }
    }

    #[test]
    fn code_mappings() {
        assert_eq!(InterfaceState::from_raw(1), InterfaceState::Connected);
        assert_eq!(InterfaceState::from_raw(4), InterfaceState::Disconnected);
        assert_eq!(InterfaceState::from_raw(99), InterfaceState::Other(99));
        assert_eq!(Phy::from_raw(10), Phy::He);
        assert_eq!(Phy::from_raw(11).label(), "802.11be");
        assert_eq!(Phy::from_raw(i32::MIN), Phy::Other(i32::MIN));
        for v in (-2..=20).chain([i32::MIN, i32::MAX]) {
            assert_eq!(Phy::from_raw(v).raw(), v);
        }
        assert_eq!(BssType::from_raw(2), BssType::Independent);
        assert_eq!(EventKind::from_acm(7, None), EventKind::ScanComplete);
        assert_eq!(
            EventKind::from_acm(8, Some(0x38001)),
            EventKind::ScanFail { reason: 0x38001 }
        );
        assert_eq!(
            EventKind::from_acm(8, None),
            EventKind::ScanFail { reason: 0 }
        );
        assert_eq!(EventKind::from_acm(26, None), EventKind::ScanListRefresh);
        assert_eq!(EventKind::from_acm(14, None), EventKind::InterfaceRemoval);
        assert_eq!(EventKind::from_acm(27, None), EventKind::Other(27));
        assert_eq!(auth_algorithm_name(7), "WPA2-Personal");
        assert_eq!(auth_algorithm_name(9), "WPA3-Personal");
        assert_eq!(cipher_algorithm_name(4), "CCMP");
        assert_eq!(
            Capability::six_ghz_hint(&[Phy::Ht, Phy::Vht]),
            SixGhzHint::No
        );
        assert_eq!(
            Capability::six_ghz_hint(&[Phy::Vht, Phy::He]),
            SixGhzHint::Possible
        );
    }

    #[test]
    fn consent_from_results() {
        let ok: io::Result<()> = Ok(());
        assert_eq!(Consent::from_result(&ok), Consent::Granted);
        let denied: io::Result<()> = Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(Consent::from_result(&denied), Consent::Denied);
        let other: io::Result<()> = Err(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(Consent::from_result(&other), Consent::Unknown);
    }

    /// On Windows, Win32 `ERROR_ACCESS_DENIED` becomes `PermissionDenied`
    /// with the raw code kept.
    #[cfg(windows)]
    #[test]
    fn access_denied_maps_to_permission_denied() {
        let e = crate::sys::win32_error(5);
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(e.raw_os_error(), Some(5));
        let denied: io::Result<()> = Err(e);
        assert_eq!(Consent::from_result(&denied), Consent::Denied);
    }

    #[test]
    fn interface_gone_is_error_not_found() {
        assert!(is_interface_gone(&io::Error::from_raw_os_error(1168)));
        assert!(!is_interface_gone(&io::Error::from_raw_os_error(5)));
        assert!(!is_interface_gone(&io::Error::from(
            io::ErrorKind::NotFound
        )));
    }

    #[cfg(not(windows))]
    #[test]
    fn off_windows_everything_is_unsupported() {
        assert_eq!(
            Client::open().unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        let (tx, _rx) = std::sync::mpsc::channel();
        assert_eq!(
            Client::open_with_events(tx).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
