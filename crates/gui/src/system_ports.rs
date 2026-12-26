//! What listens on the server, and a tunnel to it with one button. Reading the list is
//! OxideTerm's code in `oxideterm-parts`.

use crate::automation::Area as _;
use crate::i18n::tr;
use std::sync::Arc;

use oxideterm_parts::ports::{self, PortFilter, ResourcePortEntry, ResourcePortStatus};
use vault_core::{ForwardDirection, ForwardRule};

use crate::core::{lock, Core};
use crate::theme::Tokens;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub address: String,
    pub port: u16,
    pub program: String,
    /// Reachable from other computers and known to be attacked there.
    pub exposed: bool,
}

pub fn command() -> String {
    ports::build_port_snapshot_command("linux").command
}

pub fn parse(output: &str) -> Result<Vec<Service>, String> {
    let snapshot = ports::parse_port_snapshot(output);
    match snapshot.status {
        ResourcePortStatus::Available { .. } => {}
        ResourcePortStatus::Error { message } => return Err(message),
        _ => return Err(tr("The server has no program that lists ports (ss, netstat or lsof).").into()),
    }
    let tcp: Vec<ResourcePortEntry> = snapshot.entries.into_iter().filter(|e| e.protocol.to_ascii_lowercase().starts_with("tcp")).collect();
    let mut services: Vec<Service> = Vec::new();
    for entry in ports::visible_port_rows(&tcp, "", PortFilter::Listening) {
        let Ok(port) = entry.local_port.trim().parse::<u16>() else { continue };
        let service = Service { address: entry.local_address.trim().to_owned(), port, program: entry.process_name.trim().to_owned(), exposed: ports::port_is_risky_exposure(&entry) };
        // The same service listens over IPv4 and IPv6: one line is enough.
        match services.iter_mut().find(|s| s.port == port && target_host(&s.address) == target_host(&service.address)) {
            Some(known) => { known.exposed |= service.exposed; if known.program.is_empty() { known.program = service.program; } }
            None => services.push(service),
        }
    }
    services.sort_by_key(|s| s.port);
    Ok(services)
}

/// Where the server itself reaches the service.
fn target_host(address: &str) -> String {
    let bare = address.trim_start_matches('[').trim_end_matches(']');
    let bare = bare.split('%').next().unwrap_or(bare);
    match bare {
        "" | "*" | "0.0.0.0" | "::" | "::ffff:0.0.0.0" => "127.0.0.1".into(),
        v6 if v6.contains(':') => format!("[{v6}]"),
        other => other.into(),
    }
}

/// The same number here if it is free, otherwise any free one.
fn free_port(wanted: u16) -> Result<u16, String> {
    let free = |port| std::net::TcpListener::bind(("127.0.0.1", port)).and_then(|l| l.local_addr()).map(|a| a.port());
    free(wanted).or_else(|_| free(0)).map_err(|e| e.to_string())
}

fn target(service: &Service) -> String {
    format!("{}:{}", target_host(&service.address), service.port)
}

/// The running tunnel to the service: its number and the port here.
fn tunnel(core: &Core, session_id: u64, service: &Service) -> Option<(String, u16)> {
    let live = core.session(session_id)?;
    let wanted = target(service);
    let found = lock(&live.forwards).iter().filter(|f| matches!(f.state, crate::core::ForwardState::Running(_))).find_map(|f| {
        let same = f.rule.direction == ForwardDirection::Local && f.rule.target.as_ref().is_some_and(|t| t.to_string() == wanted);
        same.then(|| (f.id.clone(), f.rule.bind.port))
    });
    found
}

pub async fn forward(core: &Core, profile: &str, service: &Service) -> Result<u16, String> {
    let port = free_port(service.port)?;
    let rule = ForwardRule {
        direction: ForwardDirection::Local, bind_address: "127.0.0.1".into(), bind_port: port, target: Some(target(service)),
        comment: service.program.clone(), connect_interface: None,
    };
    core.add_tunnel(profile, &rule).await?;
    Ok(port)
}

pub fn ui(ui: &mut egui::Ui, t: &Tokens, core: &Arc<Core>, session_id: u64, profile: &str, services: &Result<Vec<Service>, String>) {
    let services = match services {
        Ok(services) if services.is_empty() => { ui.label(tr("Nothing listens on this server.")); return; }
        Ok(services) => services,
        Err(e) => { crate::automation::problem(&ui.colored_label(t.warning, crate::i18n::shown(e))); return; }
    };
    egui::ScrollArea::vertical().id_salt("system_ports").max_height(180.0).show(ui, |ui| {
        egui::Grid::new("system_ports").striped(true).num_columns(4).show(ui, |ui| {
            for service in services {
                ui.label(service.port.to_string());
                ui.label(if service.program.is_empty() { tr("unknown program") } else { &service.program })
                    .on_hover_text(tr("The names of programs of other users are shown only to an administrator."));
                ui.horizontal(|ui| {
                    ui.label(&service.address);
                    if service.exposed { crate::automation::problem(&ui.colored_label(t.warning, tr("open to the network"))); }
                });
                ui.horizontal(|ui| match tunnel(core, session_id, service) {
                    Some((id, port)) => {
                        let address = format!("127.0.0.1:{port}");
                        crate::automation::text(&ui.colored_label(t.accent, tr!("here: {address}", address)), &format!("ports.{}.address", service.port));
                        if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::COPY, tr("Copy address"))), &format!("ports.{}.copy", service.port)).clicked() { ui.ctx().copy_text(address.clone()); }
                        let scheme = if matches!(service.port, 443 | 8443 | 9443) { "https" } else { "http" };
                        if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::EXTERNAL, tr("Open in browser"))), &format!("ports.{}.browse", service.port)).clicked() {
                            if let Err(e) = open::that_detached(format!("{scheme}://{address}/")) { core.error(format!("Could not open the browser: {e}")); }
                        }
                        if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::XMARK, tr("Stop forwarding"))), &format!("ports.{}.stop", service.port)).clicked() {
                            let (core, profile) = (core.clone(), profile.to_owned());
                            core.runtime().clone().spawn(async move { if let Err(e) = core.remove_tunnel(&profile, &id).await { core.error(e); } });
                        }
                    }
                    None => {
                        let button = crate::buttons::Button::new(crate::icons::NETWORK, tr!("port" => "Forward")).hint(tr("Reach this service at an address of this computer, through the SSH connection, until you disconnect"));
                        if crate::automation::named(ui.add(button), &format!("ports.{}.forward", service.port)).clicked() {
                            let (core, profile, service) = (core.clone(), profile.to_owned(), service.clone());
                            core.runtime().clone().spawn(async move {
                                match forward(&core, &profile, &service).await {
                                    Ok(port) => core.info(format!("{profile}: port {} is now 127.0.0.1:{port} here.", service.port)),
                                    Err(e) => core.error(format!("{profile}: port {} was not forwarded: {e}", service.port)),
                                }
                            });
                        }
                    }
                });
                ui.end_row();
            }
        });
    }).anchor(ui, "ports.list");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_for_each_listening_service() {
        let output = "===PORTS===\n__OXIDE_PORT_CAPABILITY__\tfull\tlinux_ss\n\
            LISTEN 0 511 0.0.0.0:6379 0.0.0.0:* users:((\"redis-server\",pid=9,fd=6))\n\
            LISTEN 0 511 [::]:6379 [::]:* users:((\"redis-server\",pid=9,fd=7))\n\
            LISTEN 0 244 127.0.0.1:5432 0.0.0.0:*\n\
            ESTAB 0 0 10.0.0.1:22 10.0.0.2:50000\n===PORTS_END===\n";
        let services = parse(&output.replace("LISTEN", "SS\ttcp LISTEN").replace("ESTAB", "SS\ttcp ESTAB")).unwrap();
        assert_eq!(services.iter().map(|s| (s.port, s.program.as_str(), s.exposed)).collect::<Vec<_>>(), [(5432, "", false), (6379, "redis-server", true)]);
        assert_eq!(target(&services[1]), "127.0.0.1:6379");
        assert!(parse("===PORTS===\n__OXIDE_PORT_UNAVAILABLE__\n===PORTS_END===").is_err());
        assert_eq!(["*", "::1", "10.0.0.5", "127.0.0.53%lo"].map(target_host), ["127.0.0.1", "[::1]", "10.0.0.5", "127.0.0.53"]);
    }

    #[test]
    fn a_port_in_use_here_gets_another_number() {
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        assert_ne!(free_port(port).unwrap(), port);
    }
}
