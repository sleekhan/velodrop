//! mDNS / Bonjour discovery.
//!
//! Each running VeloDrop advertises a `_velodrop._tcp` service whose instance
//! name is the device name and whose TXT records carry version/OS. Browsers
//! (the `peers` command, the daemon's continuous scan that feeds
//! `peers.json`, the GUIs indirectly) resolve those instances to
//! address+port. The same code works on macOS (Bonjour) and Windows
//! (Bonjour service / native mDNS in Windows 10+).

use crate::error::{Error, Result};
use crate::protocol::{os_name, SERVICE_TYPE};
use crate::state::{PeerInfo, now_secs, write_peers};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// Keeps a `ServiceDaemon` alive while its service is advertised.
#[allow(dead_code)]
pub struct Advertiser {
    daemon: ServiceDaemon,
}

/// mDNS host names are restrictive; derive a safe one from the device name.
fn mdns_host_name(device_name: &str) -> String {
    let cleaned: String = device_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let cleaned = cleaned.trim_matches('-').to_string();
    let base = if cleaned.is_empty() {
        "velodrop".to_string()
    } else {
        cleaned
    };
    format!("{base}.local.")
}

/// Start advertising this device on the LAN.
pub fn advertise(device_name: &str, port: u16) -> Result<Advertiser> {
    let daemon = ServiceDaemon::new()
        .map_err(|e| Error::Discovery(format!("start mDNS daemon: {e}")))?;
    let mut props: HashMap<String, String> = HashMap::new();
    props.insert("name".into(), device_name.to_string());
    props.insert("os".into(), os_name().to_string());
    props.insert("version".into(), crate::protocol::PROTOCOL_VERSION.to_string());
    props.insert("port".into(), port.to_string());
    // Empty ip string + enable_addr_auto() = mdns-sd fills in the local
    // interface addresses and keeps them updated when the network changes.
    // (An empty address set without addr_auto would never be announced.)
    let host = mdns_host_name(device_name);
    let info = ServiceInfo::new(SERVICE_TYPE, device_name, &host, "", port, props)
        .map_err(|e| Error::Discovery(format!("build service info: {e}")))?
        .enable_addr_auto();
    daemon
        .register(info)
        .map_err(|e| Error::Discovery(format!("register service: {e}")))?;
    Ok(Advertiser { daemon })
}

fn peer_from_resolved(info: &mdns_sd::ResolvedService) -> PeerInfo {
    let txt = |key: &str| {
        info.get_property_val_str(key)
            .unwrap_or_default()
            .to_string()
    };
    let name = {
        let from_txt = txt("name");
        if !from_txt.is_empty() {
            from_txt
        } else {
            mdns_sd::instance_name_unescaped(info.get_fullname()).to_string()
        }
    };
    let mut addrs: Vec<String> = info
        .get_addresses_v4()
        .iter()
        .map(|a| a.to_string())
        .collect();
    // Prefer real LAN addresses; loopback (advertised on the same host in
    // tests) goes last so `addrs[0]` is the address to dial.
    addrs.sort_by_key(|a| a.starts_with("127.") || a == "::1");
    PeerInfo {
        name,
        host: info.get_hostname().trim_end_matches('.').to_string(),
        addrs,
        port: info.get_port(),
        os: {
            let o = txt("os");
            if o.is_empty() { "unknown".into() } else { o }
        },
        version: {
            let v = txt("version");
            if v.is_empty() {
                crate::protocol::PROTOCOL_VERSION.into()
            } else {
                v
            }
        },
        last_seen: now_secs(),
    }
}

/// Browse for `window` seconds and return every peer found (deduplicated).
/// Used by the one-shot `peers` command and by `send <name>` resolution.
pub fn browse_collect(window: Duration) -> Result<Vec<PeerInfo>> {
    let daemon = ServiceDaemon::new()
        .map_err(|e| Error::Discovery(format!("start mDNS daemon: {e}")))?;
    let receiver = daemon
        .browse(SERVICE_TYPE)
        .map_err(|e| Error::Discovery(format!("browse: {e}")))?;
    let mut peers: HashMap<String, PeerInfo> = HashMap::new();
    let deadline = Instant::now() + window;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match receiver.recv_deadline(deadline) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let peer = peer_from_resolved(&info);
                peers.insert(info.get_fullname().to_string(), peer);
            }
            Ok(ServiceEvent::ServiceRemoved(_ty, fullname)) => {
                peers.remove(&fullname);
            }
            Ok(_) => {}
            Err(_) => break, // timeout or channel closed
        }
    }
    let mut out: Vec<PeerInfo> = peers.into_values().collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// Continuous browsing used by the daemon: keeps `peers.json` fresh for the
/// GUIs. Runs until the process exits. The instance matching `own_name`
/// (ourselves) is filtered out.
pub fn run_browse_loop(home: &Path, own_name: &str) {
    let daemon = match ServiceDaemon::new() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("warning: mDNS daemon unavailable: {e}");
            // Still write an (empty) peers.json so GUIs have a file to read.
            write_peers(home, &[]);
            return;
        }
    };
    let receiver = match daemon.browse(SERVICE_TYPE) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("warning: mDNS browse failed: {e}");
            write_peers(home, &[]);
            return;
        }
    };
    let mut peers: HashMap<String, PeerInfo> = HashMap::new();
    // Write initial empty list so GUIs have a file to read immediately.
    write_peers(home, &[]);
    loop {
        let mut changed = false;
        match receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(ServiceEvent::ServiceResolved(info)) => {
                let peer = peer_from_resolved(&info);
                if peer.name != own_name {
                    peers.insert(info.get_fullname().to_string(), peer);
                    changed = true;
                }
            }
            Ok(ServiceEvent::ServiceRemoved(_ty, fullname)) => {
                if peers.remove(&fullname).is_some() {
                    changed = true;
                }
            }
            Ok(_) => {}
            Err(_) => {
                // mdns-sd only emits ServiceResolved once per peer (and when
                // its records change) and emits ServiceRemoved when a peer
                // leaves or its DNS-SD TTL expires. Do NOT evict peers on a
                // short wall-clock timer, or live peers vanish after 60s!
            }
        }
        if changed {
            let mut list: Vec<PeerInfo> = peers.values().cloned().collect();
            list.sort_by(|a, b| a.name.cmp(&b.name));
            write_peers(home, &list);
        }
    }
}
