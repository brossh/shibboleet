//! ARP discovery through the IP Helper API. Unlike raw frames it needs neither
//! administrator rights nor the Npcap driver.

use crate::enrichment::{send_host, ArpHost, ArpScanReport};
use std::{
    collections::HashSet,
    net::Ipv4Addr,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::{
    NetworkManagement::IpHelper::{FreeMibTable, GetIpNetTable2, SendARP, MIB_IPNET_TABLE2},
    Networking::WinSock::{NlnsProbe, AF_INET},
};

/// SendARP blocks for about three seconds when nobody answers.
const PROBES: usize = 128;

struct Network {
    address: Ipv4Addr,
    mask: u32,
}

fn networks() -> Vec<Network> {
    if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|iface| !iface.is_loopback())
        .filter_map(|iface| match iface.addr {
            if_addrs::IfAddr::V4(v4) => Some(Network { address: v4.ip, mask: v4.netmask.to_bits() }),
            _ => None,
        })
        .collect()
}

fn source_for(networks: &[Network], ip: Ipv4Addr) -> Option<Ipv4Addr> {
    networks
        .iter()
        .find(|n| n.address != ip && n.address.to_bits() & n.mask == ip.to_bits() & n.mask)
        .map(|n| n.address)
}

fn usable(mac: [u8; 6]) -> bool {
    mac != [0; 6] && mac != [0xff; 6]
}

fn neighbors() -> Vec<ArpHost> {
    let mut table: *mut MIB_IPNET_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIpNetTable2(AF_INET, &mut table) } != 0 || table.is_null() {
        return Vec::new();
    }
    let rows = unsafe { std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize) };
    let hosts = rows
        .iter()
        // Unreachable and incomplete entries hold no confirmed address.
        .filter(|row| row.State >= NlnsProbe && row.PhysicalAddressLength == 6)
        .filter_map(|row| {
            let mac: [u8; 6] = row.PhysicalAddress[..6].try_into().ok()?;
            let ip = Ipv4Addr::from(unsafe { row.Address.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
            usable(mac).then_some(ArpHost { ip, mac })
        })
        .collect();
    unsafe { FreeMibTable(table.cast()) };
    hosts
}

pub(crate) fn read_neighbor_cache(
    targets: &HashSet<Ipv4Addr>,
    outside: bool,
    tx: &mpsc::Sender<ArpHost>,
    cancel: &CancellationToken,
    found: &mut HashSet<Ipv4Addr>,
    report: &mut ArpScanReport,
) {
    let networks = networks();
    for host in neighbors() {
        if cancel.is_cancelled() {
            return;
        }
        if targets.contains(&host.ip)
            && (outside || source_for(&networks, host.ip).is_some())
            && found.insert(host.ip)
        {
            report.cache_entries += 1;
            if !send_host(tx, host, cancel) {
                return;
            }
        }
    }
}

fn resolve(ip: Ipv4Addr, source: Ipv4Addr) -> Option<[u8; 6]> {
    let mut mac = [0u8; 8];
    let mut len = 6u32;
    let status = unsafe {
        SendARP(
            u32::from_ne_bytes(ip.octets()),
            u32::from_ne_bytes(source.octets()),
            mac.as_mut_ptr().cast(),
            &mut len,
        )
    };
    let mac: [u8; 6] = mac[..6].try_into().ok()?;
    (status == 0 && len == 6 && usable(mac)).then_some(mac)
}

pub(crate) fn arp_scan(
    targets: Vec<Ipv4Addr>,
    _timeout: Duration,
    outside: bool,
    tx: mpsc::Sender<ArpHost>,
    cancel: CancellationToken,
) -> ArpScanReport {
    let mut report = ArpScanReport::default();
    let target_set: HashSet<_> = targets.iter().copied().collect();
    let mut found = HashSet::new();
    read_neighbor_cache(&target_set, outside, &tx, &cancel, &mut found, &mut report);
    let networks = networks();
    report.eligible_interfaces = networks.len();
    report.raw_interfaces = networks.len();
    // Windows resolves neighbours only, so addresses behind a router are skipped.
    let pending: Vec<_> = targets
        .into_iter()
        .filter(|ip| !found.contains(ip))
        .filter_map(|ip| source_for(&networks, ip).map(|source| (ip, source)))
        .collect();
    let next = AtomicUsize::new(0);
    let errors = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..PROBES.min(pending.len()) {
            let worker = || {
                while !cancel.is_cancelled() {
                    let Some(&(ip, source)) = pending.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        return;
                    };
                    if let Some(mac) = resolve(ip, source) {
                        if !send_host(&tx, ArpHost { ip, mac }, &cancel) {
                            return;
                        }
                    }
                }
            };
            let builder = std::thread::Builder::new().stack_size(128 * 1024);
            if let Err(error) = builder.spawn_scoped(scope, worker) {
                errors.lock().unwrap_or_else(|e| e.into_inner()).push(format!("ARP worker: {error}"));
                break;
            }
        }
    });
    report.errors = errors.into_inner().unwrap_or_else(|e| e.into_inner());
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_neighbours_on_the_same_subnet_are_probed() {
        let networks = [Network { address: Ipv4Addr::new(192, 168, 1, 7), mask: 0xffff_ff00 }];
        assert_eq!(source_for(&networks, Ipv4Addr::new(192, 168, 1, 8)), Some(networks[0].address));
        assert_eq!(source_for(&networks, Ipv4Addr::new(10, 0, 0, 8)), None);
        assert_eq!(source_for(&networks, networks[0].address), None, "our own address is not a neighbour");
    }

    #[test]
    fn a_cancelled_scan_stops_without_probing() {
        let (tx, _rx) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let started = std::time::Instant::now();
        arp_scan(vec![Ipv4Addr::new(192, 168, 1, 8)], Duration::ZERO, false, tx, cancel);
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
