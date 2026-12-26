use crate::arp::{arp_scan, read_neighbor_cache};
use futures::{stream, StreamExt};
use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    net::TcpStream,
    sync::{mpsc, Semaphore},
};
use tokio_util::sync::CancellationToken;

pub const QUICK_PORTS: &[u16] = &[22, 80, 443, 445, 3389, 5900, 139, 21, 23, 8080];
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArpHost {
    pub ip: Ipv4Addr,
    pub mac: [u8; 6],
}

pub fn vendor_for_mac(mac: [u8; 6]) -> Option<String> {
    static DB: OnceLock<Option<mac_oui::Oui>> = OnceLock::new();
    let db = DB.get_or_init(|| mac_oui::Oui::default().ok()).as_ref()?;
    let text = mac.map(|byte| format!("{byte:02x}")).join(":");
    db.lookup_by_mac(&text)
        .ok()
        .flatten()
        .map(|entry| entry.company_name.clone())
}

pub async fn probe_ports(
    ip: IpAddr,
    ports: &[u16],
    timeout: Duration,
    concurrency: usize,
    cancel: CancellationToken,
) -> Vec<u16> {
    let limit = concurrency.clamp(1, 1024);
    probe_ports_limited(
        ip,
        ports,
        timeout,
        limit,
        Arc::new(Semaphore::new(limit)),
        cancel,
    )
    .await
}

pub(crate) async fn probe_ports_limited(
    ip: IpAddr,
    ports: &[u16],
    timeout: Duration,
    concurrency: usize,
    semaphore: Arc<Semaphore>,
    cancel: CancellationToken,
) -> Vec<u16> {
    let mut pending = stream::iter(ports.iter().copied().filter(|p| *p != 0).map(|port| {
        let semaphore = Arc::clone(&semaphore);
        async move {
            let Ok(_permit) = semaphore.acquire().await else {
                return (port, false);
            };
            let result =
                tokio::time::timeout(timeout, TcpStream::connect(SocketAddr::new(ip, port))).await;
            (port, matches!(result, Ok(Ok(_))))
        }
    }))
    .buffer_unordered(concurrency.clamp(1, 1024));
    let mut open = Vec::new();
    loop {
        let result = tokio::select! { biased; _ = cancel.cancelled() => break, result = pending.next() => result };
        match result {
            Some((port, true)) => open.push(port),
            Some(_) => {}
            None => break,
        }
    }
    open.sort_unstable();
    open.dedup();
    open
}

pub(crate) fn send_host(tx: &mpsc::Sender<ArpHost>, mut host: ArpHost, cancel: &CancellationToken) -> bool {
    loop {
        if cancel.is_cancelled() {
            return false;
        }
        match tx.try_send(host) {
            Ok(()) => return true,
            Err(mpsc::error::TrySendError::Closed(_)) => return false,
            Err(mpsc::error::TrySendError::Full(value)) => {
                host = value;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[derive(Debug, Default)]
pub struct ArpScanReport {
    pub eligible_interfaces: usize,
    pub raw_interfaces: usize,
    pub cache_entries: usize,
    pub errors: Vec<String>,
}

pub(crate) async fn refresh_neighbor_cache(
    targets: Vec<Ipv4Addr>,
    outside: bool,
    tx: mpsc::Sender<ArpHost>,
    cancel: CancellationToken,
) {
    let _ = tokio::task::spawn_blocking(move || {
        let targets = targets.into_iter().collect();
        read_neighbor_cache(
            &targets,
            outside,
            &tx,
            &cancel,
            &mut HashSet::new(),
            &mut ArpScanReport::default(),
        );
    })
    .await;
}

pub async fn discover_arp(
    targets: Vec<Ipv4Addr>,
    timeout: Duration,
    allow_outside_subnet: bool,
    tx: mpsc::Sender<ArpHost>,
    cancel: CancellationToken,
) -> Result<ArpScanReport, String> {
    if targets.len() > crate::MAX_TARGETS {
        return Err("ARP target list too large".into());
    }
    tokio::task::spawn_blocking(move || {
        arp_scan(targets, timeout, allow_outside_subnet, tx, cancel)
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_oui_database_resolves_vendor() {
        assert_eq!(
            vendor_for_mac([0, 1, 0xa5, 0, 0, 1]).as_deref(),
            Some("Nextcomm, Inc")
        );
    }
    #[test]
    fn bounded_arp_delivery_stops_when_cancelled() {
        let (tx, _rx) = mpsc::channel(1);
        tx.try_send(ArpHost {
            ip: Ipv4Addr::LOCALHOST,
            mac: [0; 6],
        })
        .unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(!send_host(
            &tx,
            ArpHost {
                ip: Ipv4Addr::LOCALHOST,
                mac: [1; 6]
            },
            &cancel
        ));
    }
    #[tokio::test]
    async fn shared_limit_gates_connections() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let semaphore = Arc::new(Semaphore::new(1));
        let permit = semaphore.acquire().await.unwrap();
        let worker_limit = Arc::clone(&semaphore);
        let mut task = tokio::spawn(async move {
            probe_ports_limited(
                "127.0.0.1".parse().unwrap(),
                &[port],
                Duration::from_secs(1),
                1,
                worker_limit,
                CancellationToken::new(),
            )
            .await
        });
        assert!(tokio::time::timeout(Duration::from_millis(50), &mut task)
            .await
            .is_err());
        drop(permit);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), task)
                .await
                .unwrap()
                .unwrap(),
            vec![port]
        );
    }
    #[tokio::test]
    async fn ports_detect_listener_and_cancel() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let ip = "127.0.0.1".parse().unwrap();
        assert_eq!(
            probe_ports(
                ip,
                &[port, port],
                Duration::from_secs(1),
                2,
                CancellationToken::new()
            )
            .await,
            vec![port]
        );
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert!(probe_ports(ip, &[port], Duration::from_secs(1), 1, cancel)
            .await
            .is_empty());
    }
}
