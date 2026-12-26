
mod name_protocols;
mod names;
mod range;
pub use range::{detect_local_ranges, parse_ranges, MAX_TARGETS};
mod scan;
pub use scan::{DiscoveryMethod, Host, Preset, ScanConfig, ScanEvent, Scanner};
#[cfg_attr(windows, path = "arp_windows.rs")]
#[cfg_attr(not(windows), path = "arp_unix.rs")]
mod arp;
mod enrichment;
pub use enrichment::{
    discover_arp, probe_ports, vendor_for_mac, ArpHost, ArpScanReport, QUICK_PORTS,
};

#[cfg(feature = "smb")]
pub mod smb;
