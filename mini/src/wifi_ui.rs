//! Wi-Fi scanner and manager for pocket-ui mini (Miyoo Mini Flip & Mini Plus on Allium and OnionOS).
//!
//! Status queries are on demand. Only the Wi-Fi page requests scans.
//! Every external tool is invoked directly with `Command::args` (never shell-interpolated), `wpa_supplicant.conf`
//! is written atomically (`O_EXCL` temp file + `fsync` + `rename` with mode `0600`), control characters (`\r`, `\n`,
//! `\0`) are strictly rejected, and passwords are never written to logs.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::keyboard::{Key as KbKey, Keyboard, Outcome, Special};
use pocket_ui::pad::Button;

use crate::input::Key;

/// Default path to `wpa_supplicant.conf` on Miyoo handhelds (Allium and OnionOS).
pub const DEFAULT_WPA_CONF: &str = "/appconfigs/wpa_supplicant.conf";

/// Current Wi-Fi link status shown in the Wi-Fi page header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WifiStatus {
    Off,
    Disconnected,
    Connected { ssid: String, ip: Option<String> },
}

impl WifiStatus {
    pub fn is_on(&self) -> bool {
        !matches!(self, WifiStatus::Off)
    }

    pub fn connected_ssid(&self) -> Option<&str> {
        match self {
            WifiStatus::Connected { ssid, .. } if !ssid.is_empty() => Some(ssid.as_str()),
            _ => None,
        }
    }
}

/// One access point discovered by a scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedNetwork {
    pub ssid: String,
    pub signal_dbm: i32,
    pub bars: u8,
    pub secured: bool,
}

/// Merged display row in the Wi-Fi list (discovered and/or saved).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkEntry {
    pub ssid: String,
    /// `Some(1..=4)` when in range; `None` when saved-only and out of range.
    pub bars: Option<u8>,
    pub signal_dbm: i32,
    pub secured: bool,
    pub saved: bool,
    pub connected: bool,
}

/// Credentials supplied when connecting to a network.
/// Distinguishing `Saved` from `Open` makes it impossible to accidentally overwrite a saved WPA/WPA2 `psk`
/// with `key_mgmt=NONE` on a 1-click switch between saved networks (e.g. Home <-> Work <-> Hotspot).
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectCreds {
    /// Already saved in `wpa_supplicant.conf`: keep its existing block (`psk`, `key_mgmt`, `scan_ssid`, etc.)
    /// intact and only promote its `priority` above all other saved networks.
    Saved,
    /// Open network without password (`key_mgmt=NONE`).
    Open,
    /// Secured network with passphrase (`psk="..."`).
    Password(String),
}

impl std::fmt::Debug for ConnectCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Saved => "Saved",
            Self::Open => "Open",
            Self::Password(_) => "Password(<redacted>)",
        })
    }
}

/// Platform Wi-Fi backend (implemented by `LinuxWifi` on the device and by mock backends in host tests).
pub trait WifiBackend: Send + Sync {
    fn status(&self) -> WifiStatus;
    fn status_while(&self, _current: &dyn Fn() -> bool) -> WifiStatus { self.status() }
    /// Only in-memory snapshots are safe on the render thread.
    fn cached_status(&self) -> Option<WifiStatus> { None }
    fn cached_scan(&self, _current: &dyn Fn() -> bool) -> Option<Vec<ScannedNetwork>> { None }
    fn refresh_scan(&self, _cached: Option<&[ScannedNetwork]>, _current: &dyn Fn() -> bool) -> Result<Vec<ScannedNetwork>, String> {
        self.scan_networks()
    }
    fn connect_with_progress(&self, ssid: &str, creds: &ConnectCreds, hidden: bool, _waiting: &dyn Fn()) -> Result<WifiStatus, String> {
        self.connect(ssid, creds, hidden)
    }
    fn set_enabled(&self, on: bool) -> Result<(), String>;
    fn scan_networks(&self) -> Result<Vec<ScannedNetwork>, String>;
    fn saved_networks(&self) -> Vec<String>;
    fn connect(&self, ssid: &str, creds: &ConnectCreds, hidden: bool) -> Result<WifiStatus, String>;
    fn forget(&self, ssid: &str) -> Result<(), String>;
}

// ---- Signal strength & SSID/scan parsers ------------------------------------------------------------------------

/// Converts a signal level in dBm (negative, e.g. -52) or quality percent (positive 1..=100) into 1..=4 bars.
pub fn dbm_to_bars(signal: i32) -> u8 {
    if signal > 0 {
        return match signal {
            75.. => 4,
            50..=74 => 3,
            25..=49 => 2,
            _ => 1,
        };
    }
    match signal {
        -55..=0 => 4,
        -67..=-56 => 3,
        -78..=-68 => 2,
        _ => 1,
    }
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes printf-style byte escapes emitted by `wpa_supplicant` / `wpa_cli` / `iw` (such as `\xC3\xBC` -> `ü`,
/// `\\`, `\"`, `\t`, `\e`) into UTF-8.
pub fn unescape_wpa_ssid(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'x' if i + 3 < bytes.len() => {
                    if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 2]), hex_val(bytes[i + 3])) {
                        out.push((hi << 4) | lo);
                        i += 4;
                        continue;
                    }
                    out.push(b'\\');
                    i += 1;
                }
                b'\\' => {
                    out.push(b'\\');
                    i += 2;
                }
                b'"' => {
                    out.push(b'"');
                    i += 2;
                }
                b't' => {
                    out.push(b'\t');
                    i += 2;
                }
                b'n' => {
                    out.push(b'\n');
                    i += 2;
                }
                b'r' => {
                    out.push(b'\r');
                    i += 2;
                }
                b'e' => {
                    out.push(0x1b);
                    i += 2;
                }
                b'0'..=b'7' => {
                    let mut val = (bytes[i + 1] - b'0') as u16;
                    let mut step = 2;
                    for _ in 0..2 {
                        if i + step < bytes.len() && (b'0'..=b'7').contains(&bytes[i + step]) {
                            val = (val << 3) | (bytes[i + step] - b'0') as u16;
                            step += 1;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xff) as u8);
                    i += step;
                }
                other => {
                    out.push(other);
                    i += 2;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_hidden_ssid(ssid: &str) -> bool {
    ssid.is_empty() || ssid.bytes().all(|b| b == 0)
}

fn flags_are_secured(flags: &str) -> bool {
    let up = flags.to_ascii_uppercase();
    ["WPA", "RSN", "WEP", "SAE", "OWE", "EAP", "PSK", "CCMP", "TKIP"].iter().any(|k| up.contains(k))
}

fn push_dedup(list: &mut Vec<ScannedNetwork>, net: ScannedNetwork) {
    if is_hidden_ssid(&net.ssid) {
        return;
    }
    if let Some(existing) = list.iter_mut().find(|n| n.ssid == net.ssid) {
        if net.signal_dbm > existing.signal_dbm {
            existing.signal_dbm = net.signal_dbm;
            existing.bars = net.bars;
        }
        existing.secured |= net.secured;
    } else {
        list.push(net);
    }
}

/// Parses tab-separated `wpa_cli -i wlan0 scan_results` output.
pub fn parse_wpa_scan_results(output: &str) -> Vec<ScannedNetwork> {
    let mut nets = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() || trimmed.starts_with("bssid ") || trimmed.starts_with("bssid\t") {
            continue;
        }
        let mut cols = trimmed.splitn(5, '\t');
        let _bssid = cols.next();
        let _freq = cols.next();
        let Some(sig_s) = cols.next() else { continue };
        let Some(flags) = cols.next() else { continue };
        let raw_ssid = cols.next().unwrap_or("");
        let ssid = unescape_wpa_ssid(raw_ssid);
        if is_hidden_ssid(&ssid) {
            continue;
        }
        let signal_dbm = sig_s.trim().parse::<i32>().unwrap_or(-90);
        push_dedup(
            &mut nets,
            ScannedNetwork {
                ssid,
                signal_dbm,
                bars: dbm_to_bars(signal_dbm),
                secured: flags_are_secured(flags),
            },
        );
    }
    nets
}

/// Parses `iw dev wlan0 scan` output (`BSS ...` blocks).
pub fn parse_iw_scan(output: &str) -> Vec<ScannedNetwork> {
    let mut nets = Vec::new();
    let mut ssid: Option<String> = None;
    let mut signal_dbm: i32 = -90;
    let mut secured = false;
    let mut in_bss = false;

    let flush = |nets: &mut Vec<ScannedNetwork>, ssid: &mut Option<String>, sig: &mut i32, sec: &mut bool| {
        if let Some(name) = ssid.take() {
            push_dedup(
                nets,
                ScannedNetwork {
                    ssid: name,
                    signal_dbm: *sig,
                    bars: dbm_to_bars(*sig),
                    secured: *sec,
                },
            );
        }
        *sig = -90;
        *sec = false;
    };

    for line in output.lines() {
        let t = line.trim();
        if t.starts_with("BSS ") && t.contains('(') {
            if in_bss {
                flush(&mut nets, &mut ssid, &mut signal_dbm, &mut secured);
            }
            in_bss = true;
            continue;
        }
        if !in_bss {
            continue;
        }
        if let Some(rest) = t.strip_prefix("SSID:") {
            let raw = rest.strip_prefix(' ').unwrap_or(rest);
            let decoded = unescape_wpa_ssid(raw);
            if !is_hidden_ssid(&decoded) {
                ssid = Some(decoded);
            }
        } else if let Some(rest) = t.strip_prefix("signal:") {
            let num = rest.trim().split_whitespace().next().unwrap_or("");
            if let Ok(v) = num.parse::<f32>() {
                signal_dbm = v.round() as i32;
            }
        } else if t.starts_with("RSN:") || t.starts_with("WPA:") || (t.starts_with("capability:") && t.contains("Privacy")) {
            secured = true;
        }
    }
    if in_bss {
        flush(&mut nets, &mut ssid, &mut signal_dbm, &mut secured);
    }
    nets
}

/// Parses `iwlist wlan0 scan` output (`Cell NN - Address: ...` blocks).
pub fn parse_iwlist_scan(output: &str) -> Vec<ScannedNetwork> {
    let mut nets = Vec::new();
    let mut ssid: Option<String> = None;
    let mut signal_dbm: i32 = -90;
    let mut secured = false;
    let mut in_cell = false;

    let flush = |nets: &mut Vec<ScannedNetwork>, ssid: &mut Option<String>, sig: &mut i32, sec: &mut bool| {
        if let Some(name) = ssid.take() {
            push_dedup(
                nets,
                ScannedNetwork {
                    ssid: name,
                    signal_dbm: *sig,
                    bars: dbm_to_bars(*sig),
                    secured: *sec,
                },
            );
        }
        *sig = -90;
        *sec = false;
    };

    for line in output.lines() {
        let t = line.trim();
        if t.starts_with("Cell ") && t.contains("Address:") {
            if in_cell {
                flush(&mut nets, &mut ssid, &mut signal_dbm, &mut secured);
            }
            in_cell = true;
            continue;
        }
        if !in_cell {
            continue;
        }
        if let Some(rest) = t.strip_prefix("ESSID:") {
            let inner = rest.trim().strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(rest.trim());
            let decoded = unescape_wpa_ssid(inner);
            if !is_hidden_ssid(&decoded) {
                ssid = Some(decoded);
            }
        } else if let Some(idx) = t.find("Signal level") {
            let after = &t[idx + "Signal level".len()..];
            let after = after.trim_start_matches(['=', ':', ' ']);
            let token = after.split_whitespace().next().unwrap_or("");
            if let Some((num, den)) = token.split_once('/') {
                if let (Ok(n), Ok(d)) = (num.parse::<i32>(), den.parse::<i32>()) {
                    if d > 0 {
                        signal_dbm = (n * 100 / d).clamp(1, 100);
                    }
                }
            } else if let Ok(dbm) = token.parse::<i32>() {
                signal_dbm = dbm;
            }
        } else if t.starts_with("Encryption key:on")
            || t.contains("WPA")
            || t.contains("802.11i")
            || t.contains("RSN")
        {
            secured = true;
        }
    }
    if in_cell {
        flush(&mut nets, &mut ssid, &mut signal_dbm, &mut secured);
    }
    nets
}

/// Parses `wpa_cli -i wlan0 list_networks` output into `(network_id, ssid)` pairs.
pub fn parse_wpa_list_networks(output: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() || trimmed.starts_with("network id") {
            continue;
        }
        let mut cols = trimmed.split('\t');
        let Some(id_s) = cols.next() else { continue };
        let Ok(id) = id_s.trim().parse::<u32>() else { continue };
        let raw_ssid = cols.next().unwrap_or("");
        let ssid = unescape_wpa_ssid(raw_ssid);
        if !is_hidden_ssid(&ssid) {
            out.push((id, ssid));
        }
    }
    out
}

/// Parses `wpa_cli -i wlan0 status` into `(wpa_state, ssid, ip_address)`.
pub fn parse_wpa_status(output: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut state = None;
    let mut ssid = None;
    let mut ip = None;
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "wpa_state" => state = Some(v.trim().to_string()),
                "ssid" => {
                    let decoded = unescape_wpa_ssid(v);
                    if !is_hidden_ssid(&decoded) {
                        ssid = Some(decoded);
                    }
                }
                "ip_address" => {
                    let v = v.trim();
                    if !v.is_empty() {
                        ip = Some(v.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    (state, ssid, ip)
}

/// Extracts the first non-loopback IPv4 address from `ip -4 addr show wlan0` or BusyBox `ifconfig wlan0`.
pub fn parse_ipv4(output: &str) -> Option<String> {
    for line in output.lines() {
        let t = line.trim();
        let candidate = if let Some(rest) = t.strip_prefix("inet addr:") {
            rest.split_whitespace().next()
        } else if let Some(rest) = t.strip_prefix("inet ") {
            rest.split_whitespace().next().map(|s| s.split('/').next().unwrap_or(s))
        } else {
            None
        };
        if let Some(addr) = candidate {
            if usable_ip(addr) {
                return Some(addr.to_string());
            }
        }
    }
    None
}

fn is_valid_ipv4(s: &str) -> bool {
    let mut parts = s.split('.');
    let mut count = 0;
    for p in parts.by_ref() {
        if p.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

/// Merges discovered and saved networks, deduplicating and sorting:
/// connected first, then saved (in-range before out-of-range), then strongest signal, then SSID name.
pub fn merge_networks(scanned: &[ScannedNetwork], saved: &[String], connected_ssid: Option<&str>) -> Vec<NetworkEntry> {
    let saved_set: HashSet<&str> = saved.iter().map(String::as_str).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    for s in scanned {
        if is_hidden_ssid(&s.ssid) || !seen.insert(s.ssid.clone()) {
            continue;
        }
        let connected = connected_ssid.is_some_and(|c| c == s.ssid);
        let is_saved = saved_set.contains(s.ssid.as_str()) || connected;
        out.push(NetworkEntry {
            ssid: s.ssid.clone(),
            bars: Some(s.bars),
            signal_dbm: s.signal_dbm,
            secured: s.secured,
            saved: is_saved,
            connected,
        });
    }

    for name in saved {
        if is_hidden_ssid(name) || !seen.insert(name.clone()) {
            continue;
        }
        let connected = connected_ssid.is_some_and(|c| c == name);
        out.push(NetworkEntry {
            ssid: name.clone(),
            bars: None,
            signal_dbm: i32::MIN,
            secured: true,
            saved: true,
            connected,
        });
    }

    if let Some(cur) = connected_ssid {
        if !is_hidden_ssid(cur) && seen.insert(cur.to_string()) {
            out.push(NetworkEntry {
                ssid: cur.to_string(),
                bars: None,
                signal_dbm: i32::MIN,
                secured: true,
                saved: true,
                connected: true,
            });
        }
    }

    out.sort_by(|a, b| {
        b.connected
            .cmp(&a.connected)
            .then_with(|| b.saved.cmp(&a.saved))
            .then_with(|| b.bars.is_some().cmp(&a.bars.is_some()))
            .then_with(|| b.signal_dbm.cmp(&a.signal_dbm))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    out
}

// ---- wpa_supplicant.conf parser & atomic editor -----------------------------------------------------------------

/// Rejects control characters (`\r`, `\n`, `\0`) so no value can inject lines or blocks into `wpa_supplicant.conf`.
pub fn validate_wpa_field(value: &str, field: &str) -> Result<(), String> {
    if value.bytes().any(|b| matches!(b, b'\r' | b'\n' | b'\0')) {
        return Err(format!("Invalid {field}"));
    }
    Ok(())
}

/// Quotes a string for `wpa_supplicant.conf`, escaping `\` and `"`.
pub fn quote_wpa_string(value: &str) -> Result<String, String> {
    validate_wpa_field(value, "value")?;
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}

/// Unquotes a `ssid=...` value from `wpa_supplicant.conf` (quoted string or unquoted hex string).
pub fn unquote_wpa_ssid(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    // Unquoted even-length hex SSID (wpa_supplicant supports raw hex bytes).
    if trimmed.len() >= 2 && trimmed.len() % 2 == 0 && trimmed.bytes().all(|b| hex_val(b).is_some()) {
        let bytes: Vec<u8> = trimmed
            .as_bytes()
            .chunks_exact(2)
            .map(|p| (hex_val(p[0]).unwrap() << 4) | hex_val(p[1]).unwrap())
            .collect();
        return String::from_utf8_lossy(&bytes).into_owned();
    }
    trimmed.to_string()
}

struct WpaBlock {
    prefix: String,
    ssid: Option<String>,
    priority: i32,
    raw: String,
}

struct WpaConf {
    tail: String,
    blocks: Vec<WpaBlock>,
}

fn parse_wpa_conf(text: &str) -> WpaConf {
    let mut header = String::new();
    let mut blocks = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Find start of current line to detect `network={`.
        let line_start = i;
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
        let line_end = if i < bytes.len() { i + 1 } else { i };
        let line = &text[line_start..line_end];
        let trimmed = line.trim_start();

        if let Some(after_net) = trimmed.strip_prefix("network") {
            let after_eq = after_net.trim_start();
            if let Some(after_eq) = after_eq.strip_prefix('=') {
                if after_eq.trim_start().starts_with('{') {
                    // Scan forward to matching '}' outside quotes and comments.
                    let block_start = line_start;
                    let mut p = block_start + (line.find('{').unwrap_or(0)) + 1;
                    let mut depth: i32 = 1;
                    let mut in_quote = false;
                    let mut escape = false;
                    let mut in_comment = false;
                    while p < bytes.len() && depth > 0 {
                        let b = bytes[p];
                        if in_comment {
                            if b == b'\n' {
                                in_comment = false;
                            }
                        } else if in_quote {
                            if escape {
                                escape = false;
                            } else if b == b'\\' {
                                escape = true;
                            } else if b == b'"' {
                                in_quote = false;
                            }
                        } else {
                            match b {
                                b'#' => in_comment = true,
                                b'"' => in_quote = true,
                                b'{' => depth += 1,
                                b'}' => depth -= 1,
                                _ => {}
                            }
                        }
                        p += 1;
                    }
                    // Consume trailing spaces and newline on the closing brace line.
                    while p < bytes.len() && (bytes[p] == b' ' || bytes[p] == b'\t' || bytes[p] == b'\r') {
                        p += 1;
                    }
                    if p < bytes.len() && bytes[p] == b'\n' {
                        p += 1;
                    }
                    let mut block = parse_wpa_block(text[block_start..p].to_string());
                    block.prefix = std::mem::take(&mut header);
                    blocks.push(block);
                    i = p;
                    continue;
                }
            }
        }
        header.push_str(line);
        i = line_end;
    }

    WpaConf { tail: header, blocks }
}

fn parse_wpa_block(raw: String) -> WpaBlock {
    let mut ssid = None;
    let mut priority = 0;
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = t.split_once('=') {
            match k.trim() {
                "ssid" => {
                    let v = v.trim();
                    let value = if v.starts_with('"') {
                        &v[..=v.rfind('"').unwrap()]
                    } else {
                        v.split('#').next().unwrap()
                    };
                    let decoded = unquote_wpa_ssid(value);
                    if !decoded.is_empty() {
                        ssid = Some(decoded);
                    }
                }
                "priority" => {
                    if let Ok(p) = v.split('#').next().unwrap().trim().parse::<i32>() {
                        priority = p;
                    }
                }
                _ => {}
            }
        }
    }
    WpaBlock { prefix: String::new(), ssid, priority, raw }
}

fn render_wpa_conf(conf: &WpaConf) -> String {
    let mut out = String::new();
    for block in &conf.blocks {
        out.push_str(&block.prefix);
        out.push_str(&block.raw);
    }
    out.push_str(&conf.tail);
    out
}

/// Resolves the `wpa_supplicant.conf` path (`POCKET_MINI_WPA_CONF` env override for host tests, else `/appconfigs/wpa_supplicant.conf`).
pub fn wpa_conf_path() -> PathBuf {
    std::env::var_os("POCKET_MINI_WPA_CONF")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_WPA_CONF))
}

/// Reads saved network SSIDs from `path` (deduplicated, preserving order).
pub fn read_saved_networks(path: &Path) -> Vec<String> {
    let Ok(Some(text)) = read_conf(path) else { return Vec::new() };
    let conf = parse_wpa_conf(&text);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for b in conf.blocks {
        if let Some(ssid) = b.ssid {
            if seen.insert(ssid.clone()) {
                out.push(ssid);
            }
        }
    }
    out
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Writes `wpa_supplicant.conf` atomically using an exclusive temp file (`0600` on Unix) + `fsync` + `rename`.
pub(crate) fn write_wpa_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not prepare config folder: {e}"))?;
    }
    let stem = path.file_name().and_then(|s| s.to_str()).unwrap_or("wpa_supplicant.conf");
    let pid = std::process::id();
    let mut last_err = None;
    for _ in 0..16 {
        let seq = TMP_SEQ.fetch_add(1, Relaxed);
        let tmp = parent.join(format!(".{stem}.tmp.{pid}.{seq}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(content).and_then(|_| f.sync_all()) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("Could not write Wi-Fi config: {e}"));
                }
                drop(f);
                if let Err(e) = std::fs::rename(&tmp, path) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(format!("Could not save Wi-Fi config: {e}"));
                }
                return crate::core::saves::sync_dir(parent).map_err(|e| e.to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(e);
            }
            Err(e) => return Err(format!("Could not create temp Wi-Fi config: {e}")),
        }
    }
    Err(format!("Could not create temp Wi-Fi config: {}", last_err.map(|e| e.to_string()).unwrap_or_default()))
}

fn read_conf(path: &Path) -> Result<Option<String>, String> {
    if crate::core::saves::vacant(path) { return Ok(None); }
    crate::core::saves::read_bounded(path, 256 << 10).ok()
        .and_then(|b| String::from_utf8(b).ok()).map(Some).ok_or("Could not read Wi-Fi config".into())
}

fn checked_conf(text: &str) -> Result<WpaConf, String> {
    let conf = parse_wpa_conf(text);
    let mut names = HashSet::new();
    for block in &conf.blocks {
        let ssid = block.ssid.as_deref().ok_or("Missing network name")?;
        let mut keys = HashSet::new();
        if !names.insert(ssid) || ssid.contains('\u{fffd}') || !block.raw.trim_end().ends_with('}') {
            return Err("Ambiguous Wi-Fi profile".into());
        }
        let mut lines = block.raw.lines().map(str::trim);
        if !lines.next().is_some_and(|s| s.split('#').next().unwrap().trim_end().ends_with('{'))
            || lines.next_back() != Some("}") {
            return Err("Incomplete Wi-Fi config".into());
        }
        for line in lines.filter(|s| !s.is_empty() && !s.starts_with('#')) {
            let (key, value) = line.split_once('=').ok_or("Invalid Wi-Fi setting")?;
            if !keys.insert(key.trim()) || key.trim() == "network" || value.trim().is_empty() {
                return Err("Ambiguous Wi-Fi setting".into());
            }
        }
    }
    Ok(conf)
}

impl WpaBlock {
    fn set(&mut self, key: &str, value: Option<&str>) {
        let newline = if self.raw.contains("\r\n") { "\r\n" } else { "\n" };
        let mut out = String::new();
        for line in self.raw.split_inclusive('\n') {
            if line.split_once('=').is_some_and(|(k, _)| k.trim() == key) { continue; }
            if line.trim() == "}" {
                if let Some(v) = value { out.push_str(&format!("\t{key}={v}{newline}")); }
            }
            out.push_str(line);
        }
        self.raw = out;
    }
}

fn promote(conf: &mut WpaConf, index: usize) {
    let highest = conf.blocks.iter().map(|b| b.priority).max().unwrap_or(0);
    if highest == i32::MAX {
        for b in &mut conf.blocks {
            if b.priority == highest { b.set("priority", Some(&(highest - 1).to_string())); }
        }
    }
    let target = &mut conf.blocks[index];
    target.set("priority", Some(&highest.saturating_add(1).max(1).to_string()));
    target.set("disabled", None);
}

fn psk(value: &str) -> Result<String, String> {
    validate_wpa_field(value, "password")?;
    match value.len() {
        8..=63 => quote_wpa_string(value),
        64 if value.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(value.to_string()),
        _ => Err("Use 8 to 63 bytes or 64 hex digits".into()),
    }
}

fn candidate(text: &str, ssid: &str, creds: &ConnectCreds, hidden: bool) -> Result<String, String> {
    if !(1..=32).contains(&ssid.len()) { return Err("Invalid network name".into()); }
    let quoted = quote_wpa_string(ssid)?;
    let mut conf = checked_conf(text)?;
    let index = match conf.blocks.iter().position(|b| b.ssid.as_deref() == Some(ssid)) {
        Some(_) if matches!(creds, ConnectCreds::Open) => return Err("Network already saved".into()),
        Some(i) => i,
        None if matches!(creds, ConnectCreds::Saved) => return Err("Saved network not found".into()),
        None => {
            if text.is_empty() {
                conf.tail = "ctrl_interface=/var/run/wpa_supplicant\nupdate_config=1\n".into();
            } else if !text.ends_with('\n') { conf.tail.push('\n'); }
            let mut b = parse_wpa_block(format!("network={{\n\tssid={quoted}\n}}\n"));
            b.prefix = std::mem::take(&mut conf.tail);
            conf.blocks.push(b);
            conf.blocks.len() - 1
        }
    };
    let block = &mut conf.blocks[index];
    if hidden { block.set("scan_ssid", Some("1")); }
    match creds {
        ConnectCreds::Saved => {}
        ConnectCreds::Password(pw) => {
            block.set("psk", Some(&psk(pw)?));
            if block.raw.lines().any(|l| l.split_once('=').is_some_and(|(k, v)| k.trim() == "key_mgmt" && v.trim() == "NONE")) {
                block.set("key_mgmt", None);
            }
        }
        ConnectCreds::Open => block.set("key_mgmt", Some("NONE")),
    }
    promote(&mut conf, index);
    let new = render_wpa_conf(&conf);
    if new.len() > 256 << 10 || checked_conf(&new)?.blocks.get(index).and_then(|b| b.ssid.as_deref()) != Some(ssid) {
        return Err("Invalid Wi-Fi profile".into());
    }
    Ok(new)
}

fn digest_conf(text: &str) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(text))
}

fn undo_path(path: &Path) -> PathBuf { crate::core::saves::with_suffix(path, ".mini-undo") }

fn clear_undo(path: &Path) -> Result<(), String> {
    std::fs::remove_file(undo_path(path)).map_err(|e| e.to_string())?;
    crate::core::saves::sync_dir(path.parent().ok_or("Missing folder")?).map_err(|e| e.to_string())
}

/// Reloads need a real config file. Keep its exact prior bytes until DHCP
/// succeeds, including across a crash. Never undo somebody else's later edit.
fn rollback(path: &Path) -> Result<(), String> {
    let file = undo_path(path);
    if crate::core::saves::vacant(&file) { return Ok(()); }
    let bytes = crate::core::saves::read_bounded(&file, 2 << 20).map_err(|_| "Cannot read previous Wi-Fi settings")?;
    let (old, hash, next): (Option<String>, String, String) = serde_json::from_slice(&bytes).map_err(|_| "Invalid Wi-Fi backup")?;
    if hash != digest_conf(old.as_deref().unwrap_or_default()) { return Err("Damaged Wi-Fi backup".into()); }
    let current = read_conf(path)?;
    if current != old {
        if current.as_deref().map(digest_conf) != Some(next) {
            // The outside edit wins. Retire only our obsolete transaction.
            clear_undo(path)?;
            return Err("Wi-Fi settings changed elsewhere".into());
        }
        match old {
            Some(original) => write_wpa_atomic(path, original.as_bytes())?,
            None => std::fs::remove_file(path).map_err(|e| e.to_string())?,
        }
    }
    clear_undo(path)
}

fn edit_profile<T>(path: &Path, edit: impl FnOnce(&str) -> Result<String, String>, join: impl FnOnce() -> Result<T,String>) -> Result<T,String> {
    let old = read_conf(path)?;
    let text = old.as_deref().unwrap_or_default();
    let new = edit(text)?;
    let backup = serde_json::to_vec(&(&old, digest_conf(text), digest_conf(&new))).map_err(|_| "Cannot back up Wi-Fi settings")?;
    write_wpa_atomic(&undo_path(path), &backup)?;
    let result = (|| {
        if read_conf(path)? != old { return Err("Wi-Fi settings changed elsewhere".into()); }
        write_wpa_atomic(path, new.as_bytes())?;
        let result = join()?;
        if read_conf(path)?.as_deref() != Some(&new) { return Err("Wi-Fi settings changed elsewhere".into()); }
        Ok(result)
    })();
    if result.is_err() { rollback(path)?; } else { clear_undo(path)?; }
    result
}

fn own_profile(path: &Path) -> Result<crate::core::saves::FlockGuard, String> {
    let lock = crate::core::saves::lock_exclusive(&crate::core::saves::with_suffix(path, ".mini-lock")).map_err(|_| "Wi-Fi is busy")?;
    rollback(path)?;
    Ok(lock)
}

#[cfg(test)]
fn save_network_in_conf(path: &Path, ssid: &str, password: Option<&str>, hidden: bool) -> Result<(), String> {
    let _guard = own_profile(path)?;
    let creds = password.map_or(ConnectCreds::Open, |p| ConnectCreds::Password(p.into()));
    edit_profile(path, |t| candidate(t, ssid, &creds, hidden), || Ok(()))
}

#[cfg(test)]
fn promote_saved_network_in_conf(path: &Path, ssid: &str) -> Result<bool, String> {
    let _guard = own_profile(path)?;
    if !read_saved_networks(path).contains(&ssid.to_owned()) { return Ok(false); }
    edit_profile(path, |t| candidate(t, ssid, &ConnectCreds::Saved, false), || Ok(true))
}

fn forget_network_in_conf(path: &Path, ssid: &str) -> Result<bool, String> {
    validate_wpa_field(ssid, "network name")?;
    if !read_saved_networks(path).contains(&ssid.to_owned()) { return Ok(false); }
    edit_profile(path, |t| {
        let mut conf = checked_conf(t)?;
        let block = conf.blocks.iter_mut().find(|b| b.ssid.as_deref() == Some(ssid)).ok_or("Missing network")?;
        block.raw.clear();
        Ok(render_wpa_conf(&conf))
    }, || Ok(true))
}

// ---- Real Linux / Miyoo backend (Allium + OnionOS) --------------------------------------------------------------

const QUERY: Duration = Duration::from_millis(900);
const ASSOCIATION: Duration = Duration::from_secs(20);
const LEASE: Duration = Duration::from_secs(16);
const JOIN_ERROR: &str = "Can't join. Try 2.4 GHz and WPA2.";
const IP_ERROR: &str = "No IP address. Check the router.";

fn tool_path(name: &str) -> Option<&'static Path> {
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;
    static PATHS: OnceLock<HashMap<&str, PathBuf>> = OnceLock::new();
    PATHS.get_or_init(|| {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs: Vec<_> = ["/sbin", "/bin", "/usr/sbin", "/usr/bin", "/customer/app"]
            .into_iter().map(PathBuf::from)
            .chain(std::env::split_paths(&path).filter(|p| p.is_absolute())).collect();
        ["wpa_cli", "wpa_supplicant", "iw", "iwlist", "iwgetid", "iwconfig", "udhcpc", "ip", "ifconfig", "axp_test"]
            .into_iter().filter_map(|tool| {
                dirs.iter().map(|dir| dir.join(tool))
                    .find(|p| p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
                    .map(|p| (tool, p))
            }).collect()
    }).get(name).map(PathBuf::as_path)
}

/// A missing control socket does not mean the radio daemon is absent. Only
/// address the process managing this interface and this configuration.
fn owns_radio(cmd: &[u8], name: &str, conf: Option<&Path>) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let args: Vec<_> = cmd.split(|b| *b == 0).collect();
    let matches_option = |key: &[u8], value: &[u8]| {
        args.windows(2).any(|w| w[0] == key && w[1] == value)
            || args.iter().any(|a| a.strip_prefix(key) == Some(value))
    };
    args[0].rsplit(|b| *b == b'/').next() == Some(name.as_bytes())
        && matches_option(b"-i", b"wlan0")
        && conf.is_none_or(|p| matches_option(b"-c", p.as_os_str().as_bytes()))
}

fn signal_radio(name: &str, conf: Option<&Path>, signal: i32) -> bool {
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
        if pid <= 1 { continue; }
        let Ok(comm) = std::fs::read_to_string(entry.path().join("comm")) else { continue };
        if comm.trim() != name { continue; }
        let Ok(cmd) = std::fs::read(entry.path().join("cmdline")) else { continue };
        if owns_radio(&cmd, name, conf) {
            // SAFETY: a positive PID with the exact daemon, interface and config above.
            return unsafe { libc::kill(pid, signal) } == 0;
        }
    }
    false
}

/// Real Miyoo Mini Flip / Mini Plus backend (Allium and OnionOS).
pub struct LinuxWifi {
    sd: Option<PathBuf>,
    onion: bool,
    wpa_conf: PathBuf,
    #[cfg(test)]
    tools: Option<PathBuf>,
}

impl LinuxWifi {
    pub fn new(sd: Option<PathBuf>, onion: bool) -> Self {
        Self {
            sd,
            onion,
            wpa_conf: wpa_conf_path(),
            #[cfg(test)]
            tools: None,
        }
    }

    fn allium_base(&self) -> Option<PathBuf> {
        if self.onion {
            return None;
        }
        self.sd.as_deref().map(crate::ui::allium_base)
    }

    fn tool(&self, name: &str) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(dir) = &self.tools {
            let path = dir.join(name);
            return path.is_file().then_some(path);
        }
        tool_path(name).map(Path::to_owned)
    }

    fn run(&self, name: &str, args: &[&str], timeout: Duration) -> Option<String> {
        crate::net::run_tool(&self.tool(name)?, args, timeout, &|| true)
    }

    fn cli(&self, args: &[&str], current: &dyn Fn() -> bool) -> Option<String> {
        let mut full = vec!["-i", "wlan0"];
        if Path::new("/var/run/wpa_supplicant/wlan0").exists() {
            full.extend(["-p", "/var/run/wpa_supplicant"]);
        }
        full.extend_from_slice(args);
        let reply = self.query("wpa_cli", &full, current)?;
        // Some builds return exit code zero even for FAIL or UNKNOWN COMMAND.
        (!reply.trim().is_empty() && !reply.trim_start().starts_with("FAIL")
            && !reply.trim_start().starts_with("UNKNOWN COMMAND")).then_some(reply)
    }

    fn accepted(&self, args: &[&str]) -> bool {
        self.cli(args, &|| true).is_some_and(|s| s.trim() == "OK")
    }

    fn query(&self, name: &str, args: &[&str], current: &dyn Fn() -> bool) -> Option<String> {
        crate::net::run_tool(&self.tool(name)?, args, QUERY, current)
    }

    fn read_ip(&self, current: &dyn Fn() -> bool) -> Option<String> {
        self.query("ip", &["-4", "addr", "show", "wlan0"], current).and_then(|out| parse_ipv4(&out))
            .or_else(|| self.query("ifconfig", &["wlan0"], current).and_then(|out| parse_ipv4(&out)))
    }

    fn sync_onion_system_json(on: bool) {
        Self::sync_onion_system_json_at(Path::new("/appconfigs/system.json"), on);
    }

    fn sync_onion_system_json_at(path: &Path, on: bool) {
        let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Ok(text) = std::fs::read_to_string(&target) else { return };
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let Some(obj) = v.as_object_mut() else { return };
        obj.insert("wifi".into(), serde_json::Value::from(if on { 1 } else { 0 }));
        if let Ok(json) = serde_json::to_string_pretty(&v) {
            let _ = pocket_ui::fsutil::write_atomic(&target, json.as_bytes());
        }
    }

    fn bring_up_direct(&self) -> Result<(), String> {
        if self.tool("axp_test").is_some() {
            self.run("axp_test", &["wifion"], QUERY);
            std::thread::sleep(Duration::from_millis(600));
        }
        self.run("ifconfig", &["wlan0", "up"], QUERY);
        let conf = self.wpa_conf.to_string_lossy();
        self.run("wpa_supplicant", &["-B", "-D", "nl80211", "-i", "wlan0", "-c", &conf], Duration::from_secs(4))
            .map(|_| ()).ok_or_else(|| "Could not start Wi-Fi".into())
    }

    fn bring_down_direct(&self) {
        signal_radio("wpa_supplicant", Some(&self.wpa_conf), libc::SIGTERM);
        signal_radio("udhcpc", None, libc::SIGTERM);
        self.run("ifconfig", &["wlan0", "down"], QUERY);
        self.run("axp_test", &["wifioff"], QUERY);
    }

    fn reload(&self, scripts: &[PathBuf]) -> Result<(), String> {
        if signal_radio("wpa_supplicant", Some(&self.wpa_conf), libc::SIGHUP) {
            return Ok(());
        }
        if crate::net::run_scripts_sync(scripts) {
            return Ok(());
        }
        self.bring_up_direct()
    }

    fn select(&self, ssid: &str) -> Result<bool, String> {
        let Some(out) = self.cli(&["list_networks"], &|| true) else { return Ok(false) };
        let mut ids = parse_wpa_list_networks(&out).into_iter().filter(|(_, name)| name == ssid);
        match (ids.next(), ids.next()) {
            (Some((id, _)), None) => Ok(self.accepted(&["select_network", &id.to_string()])),
            (None, _) => Ok(false),
            _ => Err("More than one Wi-Fi profile matches".into()),
        }
    }

    fn renew_dhcp(&self) -> bool {
        // Stay in the foreground until a lease is granted. A previous subnet's
        // address may still be visible on wlan0 during association.
        let mut args = vec!["-i", "wlan0", "-f", "-n", "-q", "-t", "6", "-T", "2"];
        if Path::new("/etc/init.d/udhcpc.script").exists() {
            args.extend(["-s", "/etc/init.d/udhcpc.script"]);
        }
        self.run("udhcpc", &args, LEASE).is_some()
    }

    fn wait_for_link(&self, ssid: &str, waiting: &dyn Fn()) -> Result<WifiStatus, String> {
        let mut deadline = Instant::now() + ASSOCIATION;
        let mut leased = false;
        while Instant::now() < deadline {
            let status = self.status_while(&|| Instant::now() < deadline);
            if status.connected_ssid() == Some(ssid) {
                if !leased {
                    waiting();
                    if !self.renew_dhcp() {
                        return Err(IP_ERROR.into());
                    }
                    leased = true;
                    deadline = Instant::now() + Duration::from_secs(4);
                    continue;
                }
                if matches!(&status, WifiStatus::Connected { ip: Some(ip), .. } if usable_ip(ip)) {
                    return Ok(status);
                }
            } else if leased && status.connected_ssid().is_some() {
                return Err(JOIN_ERROR.into());
            }
            std::thread::sleep(Duration::from_millis(350));
        }
        Err(if leased { IP_ERROR } else { JOIN_ERROR }.into())
    }

    fn connect_and_select(&self, ssid: &str, creds: &ConnectCreds, hidden: bool, waiting: &dyn Fn()) -> Result<WifiStatus, String> {
        let _radio = self.radio_lock()?;
        let _guard = own_profile(&self.wpa_conf)?;
        let result = edit_profile(&self.wpa_conf, |t| {
            if hidden && !matches!(creds, ConnectCreds::Saved)
                && checked_conf(t)?.blocks.iter().any(|b| b.ssid.as_deref() == Some(ssid)) {
                return Err("Choose this network from saved networks".into());
            }
            candidate(t, ssid, creds, hidden)
        }, || {
            let scripts = if let Some(base) = self.allium_base() {
                crate::net::sync_allium_wifi_json(&base, true)?
            } else {
                if self.onion { Self::sync_onion_system_json(true); }
                Vec::new()
            };
            self.associate(ssid, waiting, &scripts)
        });
        if result.is_err() && !self.accepted(&["reconfigure"]) {
            signal_radio("wpa_supplicant", Some(&self.wpa_conf), libc::SIGHUP);
        }
        result
    }

    fn radio_lock(&self) -> Result<Option<crate::core::saves::FlockGuard>, String> {
        self.allium_base().filter(|p| p.is_dir()).as_deref().map(crate::net::radio_lock).transpose()
    }

    fn associate(&self, ssid: &str, waiting: &dyn Fn(), scripts: &[PathBuf]) -> Result<WifiStatus, String> {
        // IDs may change on reload. Never use an ID from the previous configuration.
        let mut selected = self.accepted(&["reconfigure"]) && self.select(ssid)?;
        if !selected {
            self.reload(scripts)?;
            std::thread::sleep(Duration::from_millis(250));
            selected = self.select(ssid)?;
            if !selected {
                self.accepted(&["reassociate"]);
            }
        }
        let result = self.wait_for_link(ssid, waiting);
        // select_network disables peers in memory. Restore roaming even after
        // a timeout, without persisting the temporary disabled flags.
        if selected && !self.accepted(&["enable_network", "all"]) {
            self.accepted(&["reconfigure"]);
        }
        result
    }

    fn link_without_socket(&self, current: &dyn Fn() -> bool) -> Option<String> {
        if let Some(out) = self.query("iwgetid", &["wlan0", "-r"], current) {
            let name = out.trim_end_matches(['\r', '\n']);
            if !name.is_empty() { return Some(name.into()); }
        }
        if let Some(out) = self.query("iw", &["dev", "wlan0", "link"], current) {
            if let Some(name) = out.lines().find_map(|l| l.trim_start().strip_prefix("SSID: ")) {
                return Some(unescape_wpa_ssid(name));
            }
        }
        let out = self.query("iwconfig", &["wlan0"], current)?;
        let (_, tail) = out.split_once("ESSID:\"")?;
        let (name, _) = tail.split_once('"')?;
        (!name.is_empty()).then(|| unescape_wpa_ssid(name))
    }
}

fn usable_ip(ip: &str) -> bool {
    is_valid_ipv4(ip) && !ip.starts_with("127.") && ip != "0.0.0.0" && !ip.starts_with("169.254.")
}

impl WifiBackend for LinuxWifi {
    fn status(&self) -> WifiStatus {
        self.status_while(&|| true)
    }

    fn status_while(&self, current: &dyn Fn() -> bool) -> WifiStatus {
        match std::env::var("POCKET_MINI_WIFI").as_deref() {
            Ok("none" | "off") => return WifiStatus::Off,
            Ok("up") => {
                let ssid = std::env::var("POCKET_MINI_WIFI_SSID").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "Wi-Fi".into());
                let ip = std::env::var("POCKET_MINI_WIFI_IP").ok().filter(|s| !s.is_empty());
                return WifiStatus::Connected { ssid, ip };
            }
            _ => {}
        }
        if let Some(out) = self.cli(&["status"], current) {
            let (state, ssid, ip) = parse_wpa_status(&out);
            if state.as_deref() == Some("COMPLETED") {
                // A missing or hidden name does not mean the radio is free to scan.
                let ssid = ssid.unwrap_or_default();
                let ip = ip.filter(|ip| usable_ip(ip)).or_else(|| self.read_ip(current));
                return WifiStatus::Connected { ssid, ip };
            }
            if state.is_some() {
                return WifiStatus::Disconnected;
            }
        }
        if let Some(ssid) = self.link_without_socket(current) {
            return WifiStatus::Connected { ssid, ip: self.read_ip(current) };
        }
        // Some drivers expose the carrier even when the supplicant socket is unavailable.
        if std::fs::read_to_string("/sys/class/net/wlan0/carrier").is_ok_and(|s| s.trim() == "1") {
            return WifiStatus::Connected { ssid: String::new(), ip: self.read_ip(current) };
        }
        let enabled = self.allium_base().and_then(|b| crate::net::allium_switch(&b));
        let up = std::fs::read_to_string("/sys/class/net/wlan0/flags").ok()
            .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
            .is_some_and(|flags| flags & 1 != 0);
        if up || enabled == Some(true) { WifiStatus::Disconnected } else { WifiStatus::Off }
    }

    fn set_enabled(&self, on: bool) -> Result<(), String> {
        let _radio = self.radio_lock()?;
        let _guard = own_profile(&self.wpa_conf)?;
        crate::log(&format!("wi-fi: turning {}", if on { "on" } else { "off" }));
        if let Some(base) = self.allium_base() {
            let scripts = crate::net::sync_allium_wifi_json(&base, on)?;
            if crate::net::run_scripts_sync(&scripts) {
                return Ok(());
            }
        } else if self.onion {
            Self::sync_onion_system_json(on);
            if let Some(sd) = &self.sd {
                let onion_net = sd.join(".tmp_update/script/network/update_networking.sh");
                if crate::net::run_scripts_sync(&[onion_net]) {
                    return Ok(());
                }
            }
        }
        if on {
            if !self.accepted(&["reconfigure"]) {
                self.reload(&[])?;
            }
            self.run("udhcpc", &["-i", "wlan0", "-b", "-q", "-t", "1"], Duration::from_secs(6));
        } else {
            self.bring_down_direct();
        }
        Ok(())
    }

    fn cached_scan(&self, current: &dyn Fn() -> bool) -> Option<Vec<ScannedNetwork>> {
        self.cli(&["scan_results"], current).map(|out| parse_wpa_scan_results(&out))
    }

    fn scan_networks(&self) -> Result<Vec<ScannedNetwork>, String> {
        self.refresh_scan(self.cached_scan(&|| true).as_deref(), &|| true)
    }

    fn refresh_scan(&self, cached: Option<&[ScannedNetwork]>, current: &dyn Fn() -> bool) -> Result<Vec<ScannedNetwork>, String> {
        if !current() { return Ok(Vec::new()); }
        let started = self.cli(&["scan"], current).is_some_and(|s| s.trim() == "OK");
        // A busy supplicant may already be scanning. An unchanged first reply
        // is usually the old cache, not the result of the requested scan.
        if started || cached.is_some() {
            let mut last = cached.unwrap_or_default().to_vec();
            for delay in [100, 200, 400, 700, 1000] {
                for _ in 0..delay / 25 {
                    if !current() { return Ok(Vec::new()); }
                    std::thread::sleep(Duration::from_millis(25));
                }
                let Some(nets) = self.cached_scan(current) else { break };
                if !nets.is_empty() && nets != last {
                    return Ok(nets);
                }
                last = nets;
            }
            return Ok(last);
        }

        // A driver with only wireless extensions may reject iw immediately.
        // Share one deadline and never retry a successful but empty scan.
        if !current() { return Ok(Vec::new()); }
        let limit = Duration::from_secs(3);
        let start = Instant::now();
        if let Some(iw) = self.tool("iw") {
            if let Some(out) = crate::net::run_tool(&iw, &["dev", "wlan0", "scan"], limit, current) {
                return Ok(parse_iw_scan(&out));
            }
        }
        if current() && start.elapsed() < Duration::from_millis(300) {
            if let Some(iwlist) = self.tool("iwlist") {
                let left = limit.saturating_sub(start.elapsed());
                if let Some(out) = crate::net::run_tool(&iwlist, &["wlan0", "scan"], left, current) {
                    return Ok(parse_iwlist_scan(&out));
                }
            }
        }
        Err("Can't scan. Try 2.4 GHz and WPA2.".into())
    }

    fn saved_networks(&self) -> Vec<String> {
        read_saved_networks(&self.wpa_conf)
    }

    fn connect(&self, ssid: &str, creds: &ConnectCreds, hidden: bool) -> Result<WifiStatus, String> {
        self.connect_and_select(ssid, creds, hidden, &|| {})
    }

    fn connect_with_progress(&self, ssid: &str, creds: &ConnectCreds, hidden: bool, waiting: &dyn Fn()) -> Result<WifiStatus, String> {
        self.connect_and_select(ssid, creds, hidden, waiting)
    }

    fn forget(&self, ssid: &str) -> Result<(), String> {
        let _radio = self.radio_lock()?;
        let _guard = own_profile(&self.wpa_conf)?;
        if !forget_network_in_conf(&self.wpa_conf, ssid)? { return Err("Missing network".into()); }
        if let Some(base) = self.allium_base() {
            crate::net::clear_allium_wifi_ssid(&base, ssid);
        }
        if !self.accepted(&["reconfigure"]) {
            signal_radio("wpa_supplicant", Some(&self.wpa_conf), libc::SIGHUP);
        }
        Ok(())
    }
}

// ---- Non-blocking background worker & page state ----------------------------------------------------------------

/// Activity currently running in the background Wi-Fi thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WifiOp {
    Idle,
    Reading,
    Scanning,
    Connecting(String),
    WaitingForIp(String),
    TurningOn,
    TurningOff,
    Forgetting(String),
}

struct WifiShared {
    status: WifiStatus,
    scanned: Vec<ScannedNetwork>,
    saved: Vec<String>,
    op: WifiOp,
    error: Option<String>,
}

/// Async coordinator for `Screen::Wifi`. Allocated on enter, dropped on leave (0 idle RAM).
pub struct WifiManager {
    backend: Arc<dyn WifiBackend>,
    shared: Arc<Mutex<WifiShared>>,
    fresh: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    /// Monotonic generation to drop stale results if a newer action starts.
    op_gen: Arc<AtomicU64>,
}

impl WifiManager {
    pub fn new(backend: Arc<dyn WifiBackend>) -> Self {
        let shared = Arc::new(Mutex::new(WifiShared {
            status: WifiStatus::Disconnected,
            scanned: Vec::new(),
            saved: Vec::new(),
            op: WifiOp::Idle,
            error: None,
        }));
        Self {
            backend,
            shared,
            fresh: Arc::new(AtomicBool::new(false)),
            busy: Arc::new(AtomicBool::new(false)),
            op_gen: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Relaxed)
    }

    pub fn needs_poll(&self) -> bool {
        self.busy() || self.fresh.load(Relaxed)
    }

    pub fn take_fresh(&self) -> bool {
        self.fresh.swap(false, Relaxed)
    }

    pub fn status(&self) -> WifiStatus {
        self.shared.lock().unwrap().status.clone()
    }

    pub fn op(&self) -> WifiOp {
        self.shared.lock().unwrap().op.clone()
    }

    pub fn error(&self) -> Option<String> {
        self.shared.lock().unwrap().error.clone()
    }

    pub fn entries(&self) -> Vec<NetworkEntry> {
        let g = self.shared.lock().unwrap();
        merge_networks(&g.scanned, &g.saved, g.status.connected_ssid())
    }

    /// Waits until the current background task finishes (for host tests and deterministic proofs).
    #[cfg(test)]
    pub fn settle(&self, timeout_ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        while self.busy() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn spawn_worker(&self, op: WifiOp, work: impl FnOnce(&dyn WifiBackend, &Worker) + Send + 'static) {
        let mut g = self.shared.lock().unwrap();
        let worker = Worker {
            gen: self.op_gen.fetch_add(1, Relaxed) + 1,
            op_gen: self.op_gen.clone(),
            shared: self.shared.clone(),
            fresh: self.fresh.clone(),
        };
        g.op = op;
        g.error = None;
        self.busy.store(true, Relaxed);
        self.fresh.store(true, Relaxed);
        drop(g);
        let backend = self.backend.clone();
        let busy = self.busy.clone();
        let res = std::thread::Builder::new().name("wifi-ui".into()).stack_size(96 * 1024).spawn(move || {
            work(backend.as_ref(), &worker);
            worker.publish(|g| {
                g.op = WifiOp::Idle;
                busy.store(false, Relaxed);
            });
        });
        if res.is_err() {
            let mut g = self.shared.lock().unwrap();
            g.op = WifiOp::Idle;
            g.error = Some("Could not start Wi-Fi task".into());
            self.busy.store(false, Relaxed);
            self.fresh.store(true, Relaxed);
        }
    }

    pub fn start_open(&self) {
        self.spawn_worker(WifiOp::Reading, |backend, worker| worker.load_networks(backend, false));
    }

    pub fn start_scan(&self) {
        self.spawn_worker(WifiOp::Scanning, |backend, worker| worker.load_networks(backend, true));
    }

    pub fn start_toggle(&self, on: bool) {
        let op = if on { WifiOp::TurningOn } else { WifiOp::TurningOff };
        self.spawn_worker(op, move |backend, worker| {
            if let Err(e) = backend.set_enabled(on) {
                worker.publish(|g| g.error = Some(e));
            } else if on {
                worker.publish(|g| g.op = WifiOp::Reading);
                worker.load_networks(backend, false);
                if worker.current() {
                    let status = backend.status_while(&|| worker.current());
                    worker.publish(|g| g.status = status);
                }
            } else {
                worker.publish(|g| {
                    g.status = WifiStatus::Off;
                    g.scanned.clear();
                });
            }
        });
    }

    pub fn start_connect(&self, ssid: String, creds: ConnectCreds, hidden: bool) {
        self.spawn_worker(WifiOp::Connecting(ssid.clone()), move |backend, worker| {
            let res = backend.connect_with_progress(&ssid, &creds, hidden, &|| {
                worker.publish(|g| g.op = WifiOp::WaitingForIp(ssid.clone()));
            });
            if !worker.current() { return; }
            let (status, error) = match res {
                Ok(st) => (st, None),
                Err(e) => (backend.status(), Some(e)),
            };
            let saved = backend.saved_networks();
            worker.publish(|g| {
                g.saved = saved;
                g.status = status;
                g.error = error;
            });
        });
    }

    pub fn start_forget(&self, ssid: String) {
        self.spawn_worker(WifiOp::Forgetting(ssid.clone()), move |backend, worker| {
            let res = backend.forget(&ssid);
            if !worker.current() { return; }
            let status = backend.status();
            let saved = backend.saved_networks();
            worker.publish(|g| {
                g.status = status;
                g.saved = saved;
                g.error = res.err();
            });
        });
    }
}

impl Drop for WifiManager {
    fn drop(&mut self) {
        self.op_gen.fetch_add(1, Relaxed);
    }
}

struct Worker {
    gen: u64,
    op_gen: Arc<AtomicU64>,
    shared: Arc<Mutex<WifiShared>>,
    fresh: Arc<AtomicBool>,
}

impl Worker {
    fn current(&self) -> bool {
        self.op_gen.load(Relaxed) == self.gen
    }

    // Only copy results under the lock. Never let a slow system tool stall a frame.
    fn publish(&self, update: impl FnOnce(&mut WifiShared)) {
        let mut g = self.shared.lock().unwrap();
        if self.current() {
            update(&mut g);
            self.fresh.store(true, Relaxed);
        }
    }

    fn load_networks(&self, backend: &dyn WifiBackend, explicit: bool) {
        let current = || self.current();
        if !current() { return; }
        let saved = backend.saved_networks();
        self.publish(|g| g.saved = saved);
        if !current() { return; }
        let cached = backend.cached_scan(&current);
        if let Some(nets) = &cached {
            self.publish(|g| g.scanned = nets.clone());
        }
        if !current() { return; }
        let status = backend.status_while(&current);
        // An off-channel scan can interrupt the only link on a single-radio handheld.
        // Leave the cache in place on an active link, even when it is empty.
        let scan = match status {
            WifiStatus::Off => false,
            WifiStatus::Connected { .. } => explicit,
            WifiStatus::Disconnected => true,
        };
        self.publish(|g| {
            if !status.is_on() { g.scanned.clear(); }
            g.status = status;
            if scan { g.op = WifiOp::Scanning; }
        });
        if !scan || !current() { return; }
        let scanned = backend.refresh_scan(cached.as_deref(), &current);
        self.publish(|g| match scanned {
            Ok(nets) => g.scanned = nets,
            Err(e) => g.error = Some(e),
        });
    }
}

// ---- UI Page State & Key Handling -------------------------------------------------------------------------------

/// Active sub-view inside `Screen::Wifi`.
pub enum WifiMode {
    List,
    Password {
        ssid: String,
        hidden: bool,
        kb: Keyboard,
        show_password: bool,
        note: Option<String>,
    },
    HiddenSsid {
        kb: Keyboard,
        note: Option<String>,
    },
}

/// Interactive state for `Screen::Wifi` (owned by `App` only while the Wi-Fi page is open).
pub struct WifiPage {
    pub mgr: WifiManager,
    pub sel: usize,
    pub top: usize,
    pub mode: WifiMode,
    // Preserve the highlighted network across changes in signal order.
    focus: Option<(usize, Option<String>)>,
}

/// Result of a button press on `WifiPage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiAction {
    None,
    Changed,
    Close,
    /// Wi-Fi was turned off: App should stop active background downloads.
    TurnedOff,
}

impl WifiPage {
    pub fn open(backend: Arc<dyn WifiBackend>) -> Self {
        let mgr = WifiManager::new(backend);
        mgr.start_open();
        Self {
            mgr,
            sel: 0,
            top: 0,
            mode: WifiMode::List,
            focus: None,
        }
    }

    /// Total rows in List mode: Row 0 = Wi-Fi toggle; when on: networks + "Join hidden network...".
    pub fn row_count(&self, entries: &[NetworkEntry]) -> usize {
        let on = self.is_on_view();
        if on {
            1 + entries.len() + 1
        } else {
            1
        }
    }

    /// Whether the UI currently treats Wi-Fi as enabled (including while turning on / scanning / connecting).
    pub fn is_on_view(&self) -> bool {
        match self.mgr.op() {
            WifiOp::TurningOff => false,
            WifiOp::TurningOn | WifiOp::Reading | WifiOp::Scanning | WifiOp::Connecting(_) | WifiOp::WaitingForIp(_) => true,
            _ => self.mgr.status().is_on(),
        }
    }

    pub fn on_key(&mut self, key: Key) -> WifiAction {
        match &mut self.mode {
            WifiMode::List => self.on_list_key(key),
            WifiMode::Password { .. } => self.on_password_key(key),
            WifiMode::HiddenSsid { .. } => self.on_hidden_ssid_key(key),
        }
    }

    pub fn list_entries(&mut self) -> Vec<NetworkEntry> {
        let entries = self.mgr.entries();
        if let Some((index, name)) = &mut self.focus {
            if *index == self.sel {
                self.sel = match name {
                    None => entries.len() + 1,
                    Some(ssid) => entries.iter().position(|e| e.ssid == *ssid).map_or(0, |i| i + 1),
                };
                *index = self.sel;
            } else {
                self.focus = None;
            }
        }
        entries
    }

    fn on_list_key(&mut self, key: Key) -> WifiAction {
        let previous = self.sel;
        let entries = self.list_entries();
        if previous != 0 && self.sel == 0 && matches!(key, Key::A | Key::Left | Key::Right) {
            return WifiAction::Changed;
        }
        let n = self.row_count(&entries);
        self.sel = self.sel.min(n.saturating_sub(1));

        let locked = !matches!(self.mgr.op(), WifiOp::Idle | WifiOp::Reading | WifiOp::Scanning);
        match key {
            Key::Up | Key::Down => {
                if n <= 1 { return WifiAction::None; }
                let step = if key == Key::Up { n - 1 } else { 1 };
                self.sel = (self.sel + step) % n;
                self.focus = self.sel.checked_sub(1).map(|i| (self.sel, entries.get(i).map(|e| e.ssid.clone())));
                WifiAction::Changed
            }
            Key::B | Key::Menu => WifiAction::Close,
            Key::Y => {
                if self.is_on_view() && !self.mgr.busy() {
                    self.mgr.start_scan();
                    return WifiAction::Changed;
                }
                WifiAction::None
            }
            Key::X => {
                if self.sel >= 1 && self.sel <= entries.len() && !locked {
                    let net = &entries[self.sel - 1];
                    if net.saved {
                        self.mgr.start_forget(net.ssid.clone());
                        return WifiAction::Changed;
                    }
                }
                WifiAction::None
            }
            Key::Left | Key::Right if self.sel == 0 => {
                if locked {
                    return WifiAction::None;
                }
                let want = !self.is_on_view();
                self.mgr.start_toggle(want);
                if !want {
                    self.sel = 0;
                    self.top = 0;
                    return WifiAction::TurnedOff;
                }
                WifiAction::Changed
            }
            Key::A => {
                if locked {
                    return WifiAction::None;
                }
                if self.sel == 0 {
                    let want = !self.is_on_view();
                    self.mgr.start_toggle(want);
                    if !want {
                        self.sel = 0;
                        self.top = 0;
                        return WifiAction::TurnedOff;
                    }
                    return WifiAction::Changed;
                }
                if self.sel <= entries.len() {
                    let net = &entries[self.sel - 1];
                    if net.saved {
                        // 1-click switch to an already saved network: preserves its PSK & all other saved networks.
                        self.mgr.start_connect(net.ssid.clone(), ConnectCreds::Saved, false);
                    } else if !net.secured {
                        // 1-click connect to an open network.
                        self.mgr.start_connect(net.ssid.clone(), ConnectCreds::Open, false);
                    } else {
                        self.mode = WifiMode::Password {
                            ssid: net.ssid.clone(),
                            hidden: false,
                            kb: Keyboard::default(),
                            show_password: false,
                            note: None,
                        };
                    }
                    return WifiAction::Changed;
                }
                // Last row: Join hidden network.
                self.mode = WifiMode::HiddenSsid {
                    kb: Keyboard::default(),
                    note: None,
                };
                WifiAction::Changed
            }
            _ => WifiAction::None,
        }
    }

    fn map_kb_button(key: Key) -> Option<Button> {
        Some(match key {
            Key::Up => Button::Up,
            Key::Down => Button::Down,
            Key::Left => Button::Left,
            Key::Right => Button::Right,
            Key::A => Button::East,
            Key::B => Button::South,
            Key::X => Button::North,
            Key::Y => Button::West,
            Key::Start => Button::Start,
            _ => return None,
        })
    }

    fn on_password_key(&mut self, key: Key) -> WifiAction {
        if key == Key::Menu {
            self.mode = WifiMode::List;
            return WifiAction::Changed;
        }
        let WifiMode::Password { ssid, hidden, kb, show_password, note } = &mut self.mode else {
            return WifiAction::None;
        };
        if key == Key::Select || key == Key::R {
            *show_password = !*show_password;
            return WifiAction::Changed;
        }
        if key == Key::L {
            if !kb.text.is_empty() {
                kb.text.clear();
                *note = None;
                return WifiAction::Changed;
            }
            return WifiAction::None;
        }
        let Some(btn) = Self::map_kb_button(key) else {
            return WifiAction::None;
        };
        *note = None;
        match kb.press(btn) {
            Outcome::Editing => WifiAction::Changed,
            Outcome::Cancelled => {
                self.mode = WifiMode::List;
                WifiAction::Changed
            }
            Outcome::Done(pw) => {
                let target_ssid = ssid.clone();
                let is_hidden = *hidden;
                if !is_hidden && pw.is_empty() {
                    *note = Some("Enter the network password".into());
                    return WifiAction::Changed;
                }
                if let Err(e) = if pw.is_empty() { Ok(String::new()) } else { psk(&pw) } {
                    *note = Some(e);
                    return WifiAction::Changed;
                }
                let creds = if pw.is_empty() { ConnectCreds::Open } else { ConnectCreds::Password(pw) };
                self.mode = WifiMode::List;
                self.mgr.start_connect(target_ssid, creds, is_hidden);
                WifiAction::Changed
            }
        }
    }

    fn on_hidden_ssid_key(&mut self, key: Key) -> WifiAction {
        if key == Key::Menu {
            self.mode = WifiMode::List;
            return WifiAction::Changed;
        }
        let WifiMode::HiddenSsid { kb, note } = &mut self.mode else {
            return WifiAction::None;
        };
        if key == Key::L {
            if !kb.text.is_empty() {
                kb.text.clear();
                *note = None;
                return WifiAction::Changed;
            }
            return WifiAction::None;
        }
        let Some(btn) = Self::map_kb_button(key) else {
            return WifiAction::None;
        };
        *note = None;
        match kb.press(btn) {
            Outcome::Editing => WifiAction::Changed,
            Outcome::Cancelled => {
                self.mode = WifiMode::List;
                WifiAction::Changed
            }
            Outcome::Done(name) => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    *note = Some("Enter the network name".into());
                    return WifiAction::Changed;
                }
                if let Err(e) = validate_wpa_field(&name, "network name") {
                    *note = Some(e);
                    return WifiAction::Changed;
                }
                self.mode = WifiMode::Password {
                    ssid: name,
                    hidden: true,
                    kb: Keyboard::default(),
                    show_password: false,
                    note: None,
                };
                WifiAction::Changed
            }
        }
    }
}

// ---- Crisp pixel icons (zero font glyph dependency, razor-sharp on all screens) ---------------------------------

/// Draws 4 vertical Wi-Fi signal strength bars inside `(x, base - max_h)..(x + total_w, base)`.
/// Returns total pixel width consumed.
pub fn draw_signal_bars(c: &mut Canvas, x: i32, base: i32, bars: u8, active: u32, dim: u32, unit: i32) -> i32 {
    let bw = (unit * 2).max(3);
    let gap = unit.max(2);
    let step_h = (unit * 2).max(3);
    let min_h = (unit * 2).max(4);
    let filled = bars.clamp(1, 4) as i32;
    for i in 0..4 {
        let h = min_h + i * step_h;
        let color = if i < filled { active } else { dim };
        c.rect(x + i * (bw + gap), base - h, bw, h, color);
    }
    4 * bw + 3 * gap
}

/// Width of `draw_signal_bars` for right-aligned layout calculation.
pub fn signal_bars_width(unit: i32) -> i32 {
    let bw = (unit * 2).max(3);
    let gap = unit.max(2);
    4 * bw + 3 * gap
}

/// Draws a crisp pixel padlock icon (shackle + body + keyhole) anchored at bottom `base`.
/// Returns total pixel width consumed.
pub fn draw_lock_icon(c: &mut Canvas, x: i32, base: i32, fg: u32, bg: u32, unit: i32) -> i32 {
    let u = unit.max(2);
    let body_w = u * 6;
    let body_h = u * 4;
    let body_y = base - body_h;
    // Shackle arch on top of body (centred, 4u wide, 3u tall).
    let sh_x = x + u;
    let sh_y = body_y - u * 3;
    c.rect(sh_x + u, sh_y, u * 2, u, fg); // top bar of shackle
    c.rect(sh_x, sh_y + u, u, u * 2, fg); // left leg
    c.rect(sh_x + u * 3, sh_y + u, u, u * 2, fg); // right leg
    // Padlock body.
    c.rect(x, body_y, body_w, body_h, fg);
    // Tiny keyhole cutout in centre.
    c.rect(x + u * 2 + u / 2, body_y + u, u.max(2), u * 2, bg);
    body_w
}

/// Width of `draw_lock_icon` for layout calculation.
pub fn lock_icon_width(unit: i32) -> i32 {
    unit.max(2) * 6
}

/// Human-readable label for a special key on the Wi-Fi on-screen keyboard.
pub fn kb_key_label(key: KbKey, kb: &Keyboard, done_label: &str) -> String {
    match key {
        KbKey::Char(' ') => "Space".into(),
        KbKey::Char(ch) => ch.to_string(),
        KbKey::Special(Special::Shift) => "Shift".into(),
        KbKey::Special(Special::Symbols) => if kb.symbols { "abc".into() } else { "?123".into() },
        KbKey::Special(Special::Space) => "Space".into(),
        KbKey::Special(Special::Delete) => "Del".into(),
        KbKey::Special(Special::Done) => done_label.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-wifi-ui-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_wpa_cli_scan_results_utf8_dedup_security_and_hidden() {
        // RFC 7042 documentation MACs (00:00:5e:00:53:xx) so public-tree leak scan stays clean.
        let sample = "\
bssid / frequency / signal level / flags / ssid
00:00:5e:00:53:01\t2437\t-74\t[WPA2-PSK-CCMP][ESS]\tHomeNet
00:00:5e:00:53:02\t5180\t-48\t[WPA2-PSK+SAE-CCMP][ESS]\tHomeNet
00:00:5e:00:53:03\t2412\t-61\t[WPA2-PSK-CCMP][ESS]\tCaf\\xC3\\xA9 M\\xC3\\xBCnchen
00:00:5e:00:53:04\t2462\t-54\t[ESS]\tLibrary Free
00:00:5e:00:53:05\t2437\t-50\t[WPA2-PSK-CCMP][ESS]\t
00:00:5e:00:53:06\t2437\t-52\t[WPA2-PSK-CCMP][ESS]\t\\x00\\x00\\x00
00:00:5e:00:53:07\t2412\t-84\t[WEP][ESS]\tOldRouter
";
        let nets = parse_wpa_scan_results(sample);
        assert_eq!(nets.len(), 4, "hidden/null SSIDs dropped and duplicate HomeNet merged: {nets:?}");

        let home = nets.iter().find(|n| n.ssid == "HomeNet").unwrap();
        assert_eq!(home.signal_dbm, -48, "strongest AP signal kept");
        assert_eq!(home.bars, 4);
        assert!(home.secured);

        let cafe = nets.iter().find(|n| n.ssid == "Café München").unwrap();
        assert_eq!(cafe.signal_dbm, -61);
        assert_eq!(cafe.bars, 3);
        assert!(cafe.secured);

        let open = nets.iter().find(|n| n.ssid == "Library Free").unwrap();
        assert!(!open.secured, "ESS-only network is open");
        assert_eq!(open.bars, 4);

        let weak = nets.iter().find(|n| n.ssid == "OldRouter").unwrap();
        assert!(weak.secured);
        assert_eq!(weak.bars, 1);
    }

    #[test]
    fn parses_iwlist_and_iw_fallback_outputs() {
        let iwlist = "\
wlan0     Scan completed :
          Cell 01 - Address: 00:00:5E:00:53:11
                    Channel:6
                    Quality=60/70  Signal level=-50 dBm
                    Encryption key:on
                    ESSID:\"LivingRoom\"
                    IE: IEEE 802.11i/WPA2 Version 1
          Cell 02 - Address: 00:00:5E:00:53:12
                    Quality=30/70  Signal level=-76 dBm
                    Encryption key:on
                    ESSID:\"LivingRoom\"
          Cell 03 - Address: 00:00:5E:00:53:13
                    Quality=45/70  Signal level=60/100
                    Encryption key:off
                    ESSID:\"CoffeeSpot\"
          Cell 04 - Address: 00:00:5E:00:53:14
                    Signal level=-65 dBm
                    Encryption key:on
                    ESSID:\"\"
";
        let list = parse_iwlist_scan(iwlist);
        assert_eq!(list.len(), 2, "{list:?}");
        let lr = list.iter().find(|n| n.ssid == "LivingRoom").unwrap();
        assert_eq!(lr.signal_dbm, -50);
        assert_eq!(lr.bars, 4);
        assert!(lr.secured);
        let cs = list.iter().find(|n| n.ssid == "CoffeeSpot").unwrap();
        assert!(!cs.secured);
        assert_eq!(cs.bars, 3);

        let iw = "\
BSS 00:00:5e:00:53:21(on wlan0)
\tsignal: -63.00 dBm
\tcapability: ESS Privacy ShortSlotTime (0x0431)
\tSSID: B\\xC3\\xBCro 5G
\tRSN:\t * Version: 1
BSS 00:00:5e:00:53:22(on wlan0)
\tsignal: -52.00 dBm
\tcapability: ESS (0x0421)
\tSSID: OpenHall
BSS 00:00:5e:00:53:23(on wlan0)
\tsignal: -71.00 dBm
\tcapability: ESS Privacy (0x0431)
\tSSID:\x20
";
        let iw_nets = parse_iw_scan(iw);
        assert_eq!(iw_nets.len(), 2, "{iw_nets:?}");
        let buro = iw_nets.iter().find(|n| n.ssid == "Büro 5G").unwrap();
        assert_eq!(buro.signal_dbm, -63);
        assert_eq!(buro.bars, 3);
        assert!(buro.secured);
        let open = iw_nets.iter().find(|n| n.ssid == "OpenHall").unwrap();
        assert!(!open.secured);
        assert_eq!(open.bars, 4);
    }

    #[test]
    fn parses_wpa_status_and_ipv4_from_ip_and_ifconfig() {
        let st = "bssid=00:00:5e:00:53:01\nssid=Caf\\xC3\\xA9\nwpa_state=COMPLETED\nip_address=192.0.2.42\n";
        let (state, ssid, ip) = parse_wpa_status(st);
        assert_eq!(state.as_deref(), Some("COMPLETED"));
        assert_eq!(ssid.as_deref(), Some("Café"));
        assert_eq!(ip.as_deref(), Some("192.0.2.42"));

        let ip_out = "3: wlan0: <BROADCAST,MULTICAST,UP,LOWER_UP>\n    inet 198.51.100.14/24 brd 198.51.100.255 scope global wlan0\n";
        assert_eq!(parse_ipv4(ip_out).as_deref(), Some("198.51.100.14"));

        let ifcfg = "wlan0     Link encap:Ethernet  HWaddr 00:00:5E:00:53:99\n          inet addr:203.0.113.7  Bcast:203.0.113.255  Mask:255.255.255.0\n";
        assert_eq!(parse_ipv4(ifcfg).as_deref(), Some("203.0.113.7"));
    }

    #[test]
    fn merge_networks_orders_connected_then_saved_then_signal() {
        let scanned = vec![
            ScannedNetwork { ssid: "WeakUnsaved".into(), signal_dbm: -82, bars: 1, secured: true },
            ScannedNetwork { ssid: "StrongUnsaved".into(), signal_dbm: -45, bars: 4, secured: true },
            ScannedNetwork { ssid: "SavedMid".into(), signal_dbm: -66, bars: 3, secured: true },
            ScannedNetwork { ssid: "ActiveWeak".into(), signal_dbm: -75, bars: 2, secured: true },
            ScannedNetwork { ssid: "OpenCafe".into(), signal_dbm: -58, bars: 3, secured: false },
        ];
        let saved = vec!["SavedMid".into(), "OutOfRangeHome".into(), "ActiveWeak".into()];
        let merged = merge_networks(&scanned, &saved, Some("ActiveWeak"));
        let names: Vec<&str> = merged.iter().map(|e| e.ssid.as_str()).collect();
        assert_eq!(names, vec!["ActiveWeak", "SavedMid", "OutOfRangeHome", "StrongUnsaved", "OpenCafe", "WeakUnsaved"]);
        assert!(merged[0].connected && merged[0].saved);
        assert!(merged[1].saved && merged[1].bars == Some(3));
        assert!(merged[2].saved && merged[2].bars.is_none());
        assert!(!merged[4].secured);
    }

    #[test]
    fn wpa_conf_roundtrip_preserves_headers_escapes_specials_rejects_control_chars_and_forgets() {
        let d = temp_dir("wpa-conf");
        let conf = d.join("wpa_supplicant.conf");
        let initial = "\
ctrl_interface=/var/run/wpa_supplicant
update_config=1
country=DE

network={
\tssid=\"KeepMe\"
\tpsk=\"old-pass\"
\tpriority=2
}
";
        std::fs::write(&conf, initial).unwrap();

        // Special characters including quotes, backslash, shell metacharacters, brace and Unicode.
        let weird_ssid = "Joe's \"Cozy\" \\$(id) {5G} Café";
        let weird_pass = "p@ss\"\\$(whoami);`id` 123";
        save_network_in_conf(&conf, weird_ssid, Some(weird_pass), false).unwrap();

        let text = std::fs::read_to_string(&conf).unwrap();
        assert!(text.contains("ctrl_interface=/var/run/wpa_supplicant"));
        assert!(text.contains("update_config=1"));
        assert!(text.contains("country=DE"));
        assert!(text.contains("ssid=\"KeepMe\""));
        assert!(text.contains("priority=3"));
        assert!(text.contains(r#"psk="p@ss\"\\$(whoami);`id` 123""#));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&conf).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "wpa_supplicant.conf written private 0600");
        }

        let saved = read_saved_networks(&conf);
        assert_eq!(saved, vec!["KeepMe", weird_ssid]);

        // Update existing SSID replaces it cleanly without duplicating.
        save_network_in_conf(&conf, "KeepMe", Some("updated-secret-99"), false).unwrap();
        let saved2 = read_saved_networks(&conf);
        assert_eq!(saved2.iter().filter(|s| s.as_str() == "KeepMe").count(), 1);
        let text2 = std::fs::read_to_string(&conf).unwrap();
        assert!(!text2.contains("old-pass") && text2.contains("updated-secret-99"));

        // Open network writes key_mgmt=NONE and no psk; hidden network writes scan_ssid=1.
        save_network_in_conf(&conf, "HiddenOpen", None, true).unwrap();
        let text3 = std::fs::read_to_string(&conf).unwrap();
        assert!(text3.contains("ssid=\"HiddenOpen\""));
        assert!(text3.contains("scan_ssid=1"));
        assert!(text3.contains("key_mgmt=NONE"));

        // Control characters strictly rejected and leave file intact!
        let before_reject = std::fs::read_to_string(&conf).unwrap();
        for bad in ["bad\nssid", "bad\rssid", "bad\0ssid"] {
            let err = save_network_in_conf(&conf, bad, Some("validpass"), false).unwrap_err();
            assert!(!err.contains("validpass"), "password must never leak into error string: {err}");
        }
        for bad_pw in ["line1\nnetwork={}", "cr\rinject", "nul\0byte"] {
            let err = save_network_in_conf(&conf, "SafeNet", Some(bad_pw), false).unwrap_err();
            assert!(!err.contains("inject") && !err.contains("line1"), "password must never leak into error string: {err}");
        }
        assert!(std::fs::read_to_string(&conf).unwrap() == before_reject);

        // Forget removes only the target block and keeps all other blocks & headers.
        assert!(forget_network_in_conf(&conf, weird_ssid).unwrap());
        let saved3 = read_saved_networks(&conf);
        assert_eq!(saved3, vec!["KeepMe", "HiddenOpen"]);
        assert!(std::fs::read_to_string(&conf).unwrap().contains("country=DE"));

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn promote_saved_network_preserves_psk_and_all_other_networks() {
        let d = temp_dir("wpa-promote");
        let conf = d.join("wpa_supplicant.conf");
        let initial = "\
ctrl_interface=/var/run/wpa_supplicant
update_config=1

network={
\tssid=\"HomeWiFi\"
\tpsk=\"home-secret-1\"
\tpriority=5
}

network={
\tssid=\"WorkWiFi\"
\tscan_ssid=1
\tpsk=\"work-secret-2\"
\tpriority=3
}

network={
\tssid=\"PhoneHotspot\"
\tpsk=\"hotspot-secret-3\"
}
";
        std::fs::write(&conf, initial).unwrap();

        // 1-click switch to PhoneHotspot (no priority line yet): gets priority 6, keeps psk & all 3 networks.
        assert!(promote_saved_network_in_conf(&conf, "PhoneHotspot").unwrap());
        let after1 = std::fs::read_to_string(&conf).unwrap();
        assert_eq!(read_saved_networks(&conf), vec!["HomeWiFi", "WorkWiFi", "PhoneHotspot"]);
        assert!(after1.contains("psk=\"home-secret-1\""));
        assert!(after1.contains("psk=\"work-secret-2\""));
        assert!(after1.contains("psk=\"hotspot-secret-3\""));
        assert!(!after1.contains("key_mgmt=NONE"));
        assert!(after1.contains("priority=6"));

        // 1-click switch to WorkWiFi (existing priority=3): updated to priority=7, scan_ssid=1 and PSK preserved.
        assert!(promote_saved_network_in_conf(&conf, "WorkWiFi").unwrap());
        let after2 = std::fs::read_to_string(&conf).unwrap();
        assert_eq!(read_saved_networks(&conf), vec!["HomeWiFi", "WorkWiFi", "PhoneHotspot"]);
        assert!(after2.contains("scan_ssid=1"));
        assert!(after2.contains("psk=\"work-secret-2\""));
        assert!(after2.contains("priority=7"));
        assert!(!after2.contains("priority=3"));

        // Promoting an unsaved network returns Ok(false) and does not modify the file.
        assert!(!promote_saved_network_in_conf(&conf, "UnknownNet").unwrap());
        assert!(std::fs::read_to_string(&conf).unwrap() == after2);

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn parses_wpa_cli_list_networks_with_utf8_and_flags() {
        let sample = "\
network id / ssid / bssid / flags
0\tHomeWiFi\tany\t[CURRENT]
1\tWork Office\tany\t[DISABLED]
2\tCaf\\xC3\\xA9 Hotspot\tany
3\t\tany
";
        let list = parse_wpa_list_networks(sample);
        assert_eq!(
            list,
            vec![
                (0, "HomeWiFi".into()),
                (1, "Work Office".into()),
                (2, "Café Hotspot".into()),
            ]
        );
    }

    fn tool(dir: &Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let script = format!("#!/bin/sh\ncd \"$(dirname \"$0\")\" || exit 1\n{body}\n");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn fixture(dir: &Path) -> LinuxWifi {
        let wpa_conf = dir.join("wifi.conf");
        std::fs::write(&wpa_conf, concat!(
            "country=GB\nnetwork={\n ssid=\"Office\"\n priority=2147483647 # preferred\n key_mgmt=NONE\n}\n",
            "network={\n ssid=\"Home\" # keep\n scan_ssid=1\n disabled=1\n id_str=\"room\"\n key_mgmt=NONE\n}\n",
        )).unwrap();
        LinuxWifi { sd: None, onion: false, wpa_conf, tools: Some(dir.to_owned()) }
    }

    fn wait_until(test: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !test() {
            assert!(Instant::now() < deadline, "timed out waiting for Wi-Fi");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const CLI: &str = r#"
while [ "$1" = -p ] || [ "$1" = -i ]; do shift 2; done
echo "$1 $2" >> calls
case "$1" in
    reconfigure) if [ -f reject_reload ]; then echo FAIL; else echo OK; fi ;;
    list_networks) printf '0\tOffice\tany\t[CURRENT]\n7\tHome\tany\n' ;;
    select_network)
        if [ "$2" != 7 ] || [ -f reject_select ]; then echo FAIL; else touch home; echo OK; fi ;;
    enable_network) echo OK ;;
    status)
        if [ -f offline ] && [ ! -f home ]; then echo wpa_state=DISCONNECTED; exit 0; fi
        if [ -f home ]; then echo ssid=Home; else echo ssid=Office; fi
        if [ -f lease ]; then echo ip_address=192.0.2.8; else echo ip_address=198.51.100.4; fi
        echo wpa_state=COMPLETED ;;
    scan_results)
        if [ -f active ] && [ -f release ]; then name=New; else name=Cafe; fi
        printf 'ap\t2412\t-55\t[ESS]\t%s\n' "$name" ;;
    scan) touch active; echo OK ;;
    *) echo FAIL ;;
esac
"#;

    #[test]
    fn switch_keeps_office_and_waits_for_home_lease_before_restoring_roaming() {
        let d = temp_dir("switch");
        let backend = fixture(&d);
        tool(&d, "wpa_cli", CLI);
        tool(&d, "udhcpc", r#"
            [ -f home ] || exit 1
            touch waiting
            for i in $(seq 1 150); do [ -f release ] && break; sleep 0.02; done
            [ -f release ] && touch lease
        "#);
        let mgr = WifiManager::new(Arc::new(backend));
        mgr.start_connect("Home".into(), ConnectCreds::Saved, false);
        wait_until(|| d.join("waiting").exists());
        let progress = mgr.op();
        let calls = std::fs::read_to_string(d.join("calls")).unwrap();
        std::fs::write(d.join("release"), "").unwrap();
        mgr.settle(3000);
        assert_eq!(progress, WifiOp::WaitingForIp("Home".into()));
        let path = d.join("wifi.conf");
        let after = parse_wpa_conf(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(read_saved_networks(&path), ["Office", "Home"]);
        let home = &after.blocks[1];
        assert!(home.priority > after.blocks[0].priority);
        assert!(home.raw.contains("scan_ssid=1") && home.raw.contains("id_str=\"room\""));
        assert!(!home.raw.contains("disabled=1"));
        assert!(!calls.contains("enable_network"));
        assert_eq!(mgr.status(), WifiStatus::Connected { ssid: "Home".into(), ip: Some("192.0.2.8".into()) });
        assert!(std::fs::read_to_string(d.join("calls")).unwrap().contains("enable_network all"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn missing_socket_or_failed_cli_reloads_instead_of_waiting_for_office() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for fail in ["no_socket", "reject_reload", "reject_select"] {
            let d = temp_dir(fail);
            let mut wifi = fixture(&d);
            wifi.sd = Some(d.clone());
            tool(&d, ".allium/scripts/wifi-on.sh", "touch ../../home");
            if fail != "no_socket" {
                tool(&d, "wpa_cli", CLI);
                std::fs::write(d.join(fail), "").unwrap();
            } else {
                tool(&d, "iwgetid", "if [ -f home ]; then echo Home; else echo Office; fi");
                tool(&d, "ifconfig", "if [ -f lease ]; then echo 'inet addr:192.0.2.8'; fi");
            }
            tool(&d, "udhcpc", "[ -f home ] && touch lease");
            let st = wifi.connect("Home", &ConnectCreds::Saved, false).unwrap();
            assert_eq!(st, WifiStatus::Connected { ssid: "Home".into(), ip: Some("192.0.2.8".into()) });
            assert!(d.join("home").exists());
            assert_eq!(read_saved_networks(&wifi.wpa_conf), ["Office", "Home"]);
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn reload_only_targets_the_daemon_for_our_interface_and_config() {
        let conf = Some(Path::new("/appconfigs/wpa_supplicant.conf"));
        let daemon = "wpa_supplicant";
        assert!(owns_radio(b"/customer/app/wpa_supplicant\0-B\0-iwlan0\0-c\0/appconfigs/wpa_supplicant.conf\0", daemon, conf));
        assert!(owns_radio(b"wpa_supplicant\0-i\0wlan0\0-c/appconfigs/wpa_supplicant.conf\0", daemon, conf));
        assert!(!owns_radio(b"wpa_supplicant\0-iwlan1\0-c/appconfigs/wpa_supplicant.conf\0", daemon, conf));
        assert!(!owns_radio(b"wpa_supplicant\0-iwlan0\0-c/other\0", daemon, conf));
    }

    #[test]
    fn running_daemon_without_socket_gets_a_targeted_reload() {
        let d = temp_dir("reload");
        let wifi = fixture(&d);
        std::os::unix::fs::symlink("/bin/sh", d.join("wpa_supplicant")).unwrap();
        let mut daemon = std::process::Command::new(d.join("wpa_supplicant"))
            .current_dir(&d)
            .args(["-c", "trap 'touch home; exit 0' HUP; touch ready; for i in $(seq 1 100); do sleep 0.02; done; exit 1",
                   "wifi", "-iwlan0", "-c"])
            .arg(&wifi.wpa_conf).spawn().unwrap();
        tool(&d, "iwgetid", "[ -f home ] && echo Home");
        tool(&d, "ifconfig", "echo 'inet addr:192.0.2.8'");
        tool(&d, "udhcpc", "[ -f home ]");
        wait_until(|| d.join("ready").exists());
        let result = wifi.connect("Home", &ConnectCreds::Saved, false);
        assert!(daemon.wait().unwrap().success());
        assert_eq!(result.unwrap().connected_ssid(), Some("Home"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn no_socket_uses_one_driver_and_empty_results_do_not_cascade() {
        let d = temp_dir("driver");
        let wifi = fixture(&d);
        tool(&d, "iw", "touch driver");
        tool(&d, "iwlist", "touch second");
        assert!(wifi.scan_networks().unwrap().is_empty());
        assert!(d.join("driver").exists() && !d.join("second").exists());
        std::fs::remove_file(d.join("driver")).unwrap();
        tool(&d, "wpa_cli", "case \"$*\" in *scan_results) echo 'bssid / frequency / signal level / flags / ssid';; *) echo OK;; esac");
        assert!(wifi.scan_networks().unwrap().is_empty());
        assert!(!d.join("driver").exists() && !d.join("second").exists());
        std::fs::remove_file(d.join("wpa_cli")).unwrap();
        tool(&d, "iw", "exit 1");
        assert!(wifi.scan_networks().unwrap().is_empty());
        assert!(d.join("second").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn updating_credentials_keeps_hidden_and_vendor_fields_and_unreadable_profiles() {
        let d = temp_dir("resave");
        let wifi = fixture(&d);
        let path = &wifi.wpa_conf;
        save_network_in_conf(path, "Home", Some("temporary"), false).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        let conf = parse_wpa_conf(&text);
        assert_eq!(conf.blocks.len(), 2);
        let home = &conf.blocks[1];
        assert!(home.raw.contains("scan_ssid=1") && home.raw.contains("id_str=\"room\""));
        assert!(!home.raw.contains("key_mgmt=NONE"));
        assert!(home.priority > conf.blocks[0].priority);
        for damaged in [b"network={\nssid=\"Office\"\n".as_slice(), b"\xff"] {
            std::fs::write(path, damaged).unwrap();
            assert!(save_network_in_conf(path, "Home", None, false).is_err());
            assert!(std::fs::read(path).unwrap() == damaged);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn rc2_profile_edits_preserve_exact_bytes_and_reject_bad_credentials() {
        let d = temp_dir("preservation");
        let p = d.join("wifi.conf");
        let head = "# base\r\nnetwork={\r\n ssid=\"First\"\r\n psk=\"unchanged\"\r\n}\r\n# middle\r\ncountry=AT\r\n";
        let target = "network={\r\n  ssid=\"Home\"\r\n  psk=\"previous\"\r\n  vendor=1 # local\r\n}\r\n";
        let tail = "# bottom\r\nfoo=bar";
        let original = format!("{head}{target}{tail}");
        std::fs::write(&p, &original).unwrap();
        for bad in [None, Some(""), Some("seven77"), Some("ééé"), Some(&"g".repeat(64)), Some(&"a".repeat(65))] {
            assert!(save_network_in_conf(&p, "Home", bad, true).is_err());
            assert!(std::fs::read_to_string(&p).unwrap() == original);
        }
        let hex = "abcdef01".repeat(8);
        save_network_in_conf(&p, "Home", Some(&hex), true).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with(head) && text.ends_with(tail));
        assert!(text.contains(&format!("psk={hex}\r\n")) && text.contains("  vendor=1 # local\r\n"));
        assert!(forget_network_in_conf(&p, "Home").unwrap());
        assert!(std::fs::read_to_string(&p).unwrap() == format!("{head}{tail}"));
        let duplicate = format!("{original}\n{target}");
        std::fs::write(&p, &duplicate).unwrap();
        assert!(forget_network_in_conf(&p, "Home").is_err());
        assert!(promote_saved_network_in_conf(&p, "Home").is_err());
        assert!(std::fs::read_to_string(&p).unwrap() == duplicate);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn rc3_external_edit_does_not_lock_future_wifi_actions() {
        let d = temp_dir("external-edit");
        let wifi = fixture(&d);
        let path = &wifi.wpa_conf;
        let external = "# kept by another writer\n";
        let result = edit_profile(path, |t| candidate(t, "Home", &ConnectCreds::Saved, false), || {
            std::fs::write(path, external).unwrap();
            Err::<(),_>("offline".into())
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), external);
        save_network_in_conf(path, "New", None, false).unwrap();
        assert!(read_saved_networks(path).contains(&"New".to_owned()));
        assert!(std::fs::read_to_string(path).unwrap().contains(external));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn rc2_failed_join_rolls_back_and_excludes_a_second_worker() {
        let d = temp_dir("rollback");
        let wifi = fixture(&d);
        let path = &wifi.wpa_conf;
        let old = std::fs::read(path).unwrap();
        tool(&d, "wpa_cli", CLI);
        tool(&d, "udhcpc", "exit 1");
        let other = LinuxWifi { sd: None, onion: false, wpa_conf: path.clone(), tools: Some(d.clone()) };
        let observed = std::cell::Cell::new(false);
        assert!(wifi.connect("Home", &ConnectCreds::Open, true).is_err());
        assert!(std::fs::read(path).unwrap() == old);
        let joined = wifi.connect_with_progress("Home", &ConnectCreds::Password("test-only".into()), false, &|| {
            assert!(other.forget("Office").is_err());
            assert!(other.set_enabled(false).is_err());
            observed.set(true);
        });
        assert!(observed.get() && joined.is_err());
        assert!(std::fs::read(path).unwrap() == old);
        assert!(crate::core::saves::vacant(&undo_path(path)));
        let external = b"# another writer\n";
        let failed = edit_profile(path, |t| candidate(t, "Home", &ConnectCreds::Saved, false), || {
            std::fs::write(path, external).unwrap();
            Err::<(),_>("offline".into())
        });
        assert!(failed.is_err());
        assert_eq!(std::fs::read(path).unwrap(), external);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn lease_failure_rejects_stale_ip_and_restores_roaming() {
        let d = temp_dir("lease-error");
        let wifi = fixture(&d);
        tool(&d, "wpa_cli", CLI);
        tool(&d, "udhcpc", "exit 1");
        let err = wifi.connect("Home", &ConnectCreds::Saved, false).unwrap_err();
        assert!(err.contains("IP"));
        assert!(std::fs::read_to_string(d.join("calls")).unwrap().contains("enable_network all"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn connected_browsing_is_passive_and_only_y_refreshes_without_changing_profiles() {
        let d = temp_dir("browse");
        let wifi = fixture(&d);
        let original = std::fs::read(&wifi.wpa_conf).unwrap();
        tool(&d, "wpa_cli", CLI);
        tool(&d, "iw", "touch fallback");
        tool(&d, "iwlist", "touch fallback");
        std::fs::write(d.join("release"), "").unwrap();
        let mut page = WifiPage::open(Arc::new(wifi));
        page.mgr.settle(3000);
        assert!(!page.mgr.busy());
        assert_eq!(page.mgr.status(), WifiStatus::Connected { ssid: "Office".into(), ip: Some("198.51.100.4".into()) });
        for _ in 0..3 {
            assert_eq!(page.on_key(Key::Down), WifiAction::Changed);
        }
        let calls = || std::fs::read_to_string(d.join("calls")).unwrap();
        assert!(calls().lines().all(|l| matches!(l.trim(), "status" | "scan_results")), "{}", calls());
        assert!(!d.join("fallback").exists());
        let items = page.list_entries();
        assert!(items[0].connected && items[0].ssid == "Office");
        assert!(items.iter().any(|e| e.ssid == "Cafe" && e.bars.is_some()));
        assert!(items.iter().any(|e| e.ssid == "Home" && e.saved));

        assert_eq!(page.on_key(Key::Y), WifiAction::Changed);
        page.mgr.settle(3000);
        assert!(!page.mgr.busy());
        assert!(page.list_entries().iter().any(|e| e.ssid == "New"));
        assert_eq!(calls().lines().filter(|l| l.trim() == "scan").count(), 1);
        assert!(calls().lines().all(|l| matches!(l.trim(), "status" | "scan_results" | "scan")), "{}", calls());
        assert_eq!(page.mgr.status().connected_ssid(), Some("Office"));
        assert_eq!(std::fs::read(d.join("wifi.conf")).unwrap(), original);
        assert!(!d.join("fallback").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn connected_without_a_name_or_cache_does_not_probe_the_radio() {
        let d = temp_dir("empty-cache");
        let wifi = fixture(&d);
        tool(&d, "wpa_cli", r#"
            case "$*" in
                *status) echo wpa_state=COMPLETED ;;
                *scan_results) echo FAIL ;;
                *) touch active; echo FAIL ;;
            esac
        "#);
        tool(&d, "iw", "touch active");
        tool(&d, "iwlist", "touch active");
        let page = WifiPage::open(Arc::new(wifi));
        page.mgr.settle(3000);
        assert!(!page.mgr.busy());
        assert!(matches!(page.mgr.status(), WifiStatus::Connected { ip: None, .. }));
        assert!(page.mgr.entries().iter().any(|e| e.ssid == "Home" && e.saved));
        assert!(!d.join("active").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn saved_and_cached_rows_are_actionable_before_scan_and_refresh_live() {
        for choose in [false, true] {
            let d = temp_dir("cached");
            std::fs::write(d.join("offline"), "").unwrap();
            let wifi = fixture(&d);
            tool(&d, "wpa_cli", CLI);
            tool(&d, "udhcpc", "touch lease");
            let mut page = WifiPage::open(Arc::new(wifi));
            wait_until(|| d.join("active").exists());
            let items = page.mgr.entries();
            assert!(items.iter().any(|e| e.ssid == "Cafe" && e.bars.is_some()));
            assert!(items.iter().any(|e| e.ssid == "Home" && e.saved));
            let calls = std::fs::read_to_string(d.join("calls")).unwrap();
            assert!(calls.starts_with("scan_results "));
            assert!(page.mgr.busy());
            assert!(page.mgr.take_fresh());
            if choose {
                page.sel = 1 + items.iter().position(|e| e.ssid == "Home").unwrap();
                assert_eq!(page.on_key(Key::A), WifiAction::Changed);
                page.mgr.settle(3000);
                assert_eq!(page.mgr.status().connected_ssid(), Some("Home"));
            } else {
                std::fs::write(d.join("release"), "").unwrap();
                page.mgr.settle(3000);
                assert!(page.mgr.take_fresh());
                assert!(page.mgr.entries().iter().any(|e| e.ssid == "New"));
            }
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn closing_page_stops_scan_before_polling_or_driver_fallback() {
        let d = temp_dir("cancel");
        std::fs::write(d.join("offline"), "").unwrap();
        let wifi = Arc::new(fixture(&d));
        tool(&d, "wpa_cli", CLI);
        tool(&d, "iw", "touch fallback");
        tool(&d, "iwlist", "touch fallback");
        let page = WifiPage::open(wifi.clone());
        wait_until(|| d.join("active").exists());
        drop(page);
        wait_until(|| Arc::strong_count(&wifi) == 1);
        let calls = std::fs::read_to_string(d.join("calls")).unwrap();
        assert_eq!(calls.matches("scan_results").count(), 1);
        assert!(!d.join("fallback").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn slow_status_never_blocks_quick_settings_system_info_or_wifi() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = temp_dir("fast-open");
        let wifi = fixture(&d);
        tool(&d, "wpa_cli", r#"
            case "$*" in
                *status) sleep 0.25; echo wpa_state=DISCONNECTED ;;
                *) echo FAIL ;;
            esac
        "#);
        let mut app = crate::ui::App::new(Vec::new(), &d);
        app.wifi = true;
        app.wifi_backend = Some(Arc::new(wifi));
        for (open, budget) in [
            (crate::ui::App::open_quick_settings as fn(&mut crate::ui::App), 16),
            (crate::ui::App::open_system_info, 50),
            (crate::ui::App::open_wifi, 50),
        ] {
            let now = Instant::now();
            open(&mut app);
            let elapsed = now.elapsed();
            eprintln!("Opening {:?} took {elapsed:?}", app.screen);
            assert!(elapsed < Duration::from_millis(budget), "opening took {elapsed:?}");
            assert!(app.wifi_busy());
            let mut changed = false;
            while app.wifi_busy() {
                changed |= app.wifi_fresh();
                assert!(now.elapsed() < Duration::from_secs(3));
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(changed);
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn credentials_stay_out_of_diagnostics_and_subprocess_arguments() {
        let marker = "fixture-private-value";
        if std::env::var_os("MINI_TEST_LOG_CHILD").is_some() {
            let d = temp_dir("diagnostics");
            let wifi = fixture(&d);
            tool(&d, "wpa_cli", &format!("echo \"$*\" >> args\n{CLI}"));
            tool(&d, "udhcpc", "echo \"$*\" >> args; exit 1");
            let creds = ConnectCreds::Password(marker.into());
            let err = wifi.connect("Home", &creds, false).unwrap_err();
            assert!(!format!("{creds:?} {err}").contains(marker));
            assert!(!std::fs::read_to_string(d.join("args")).unwrap().contains(marker));
            std::fs::remove_dir_all(d).unwrap();
            return;
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "wifi_ui::tests::credentials_stay_out_of_diagnostics_and_subprocess_arguments", "--nocapture"])
            .env("MINI_TEST_LOG_CHILD", "1").output().unwrap();
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        for bytes in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(bytes);
            assert!(!text.contains(marker) && !text.contains("psk="));
        }
    }

    #[test]
    fn sync_onion_system_json_preserves_symlink() {
        let d = temp_dir("onion-symlink");
        let sdcard = d.join("sdcard");
        let appconfigs = d.join("appconfigs");
        std::fs::create_dir_all(&sdcard).unwrap();
        std::fs::create_dir_all(&appconfigs).unwrap();
        let target = sdcard.join("system.json");
        std::fs::write(&target, r#"{"wifi": 0, "theme": "default"}"#).unwrap();
        let link = appconfigs.join("system.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        LinuxWifi::sync_onion_system_json_at(&link, true);

        assert!(
            std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink(),
            "system.json symlink must not be replaced by a regular file"
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), target);
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed["wifi"], 1);
        assert_eq!(parsed["theme"], "default");

        LinuxWifi::sync_onion_system_json_at(&link, false);
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed["wifi"], 0);

        std::fs::remove_dir_all(d).unwrap();
    }
}
