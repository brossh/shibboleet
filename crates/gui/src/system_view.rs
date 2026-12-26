use crate::automation::Area as _;
use crate::i18n::tr;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use crate::theme::Tokens;
use ssh_transport::SshSession;

const COMMAND: &str = r#"export LC_ALL=C
printf '[uptime]\n'; uptime
printf '[load]\n'; if [ -r /proc/loadavg ]; then awk '{print $1, $2, $3}' /proc/loadavg; else uptime | sed 's/.*load averages\{0,1\}: *//; s/,//g'; fi
printf '[mem]\n'; if [ -r /proc/meminfo ]; then awk '/^MemTotal:/ {t=$2} /^MemAvailable:/ {a=$2; found=1} /^MemFree:/ {f=$2} /^Buffers:/ {b=$2} /^Cached:/ {c=$2} /^SwapTotal:/ {s=$2} /^SwapFree:/ {sf=$2} END {if (!found) a=f+b+c; print t, t-a, s, s-sf}' /proc/meminfo; elif command -v free >/dev/null 2>&1; then free -k | awk '/^Mem:/ {t=$2; u=$3} /^Swap:/ {print t,u,$2,$3}'; else vm_stat 2>/dev/null; sysctl hw.memsize 2>/dev/null; swapinfo -k 2>/dev/null; fi
printf '[disk]\n'; df -Pk 2>/dev/null
printf '[inodes]\n'; df -Pi 2>/dev/null
printf '[cores]\n'; getconf _NPROCESSORS_ONLN 2>/dev/null || nproc 2>/dev/null
printf '[time]\n'; date +%s 2>/dev/null
printf '[reboot]\n'; [ -e /var/run/reboot-required ] && echo yes
printf '[failed]\n'; if command -v systemctl >/dev/null 2>&1 && units=$(systemctl --failed --no-legend --plain 2>/dev/null); then echo -asked; printf '%s\n' "$units" | awk '{print $1}' | head -n 20; fi
printf '[process]\n'; if ps -eo pid=,pcpu=,pmem=,args= >/dev/null 2>&1; then ps -eo pid=,pcpu=,pmem=,args= | sort -k2,2nr | head -n 30; elif ps -axo pid=,pcpu=,pmem=,command= >/dev/null 2>&1; then ps -axo pid=,pcpu=,pmem=,command= | sort -k2,2nr | head -n 30; else ps; fi"#;

#[derive(Default)]
pub struct Metrics {
    uptime: Option<String>,
    loadavg: Option<String>,
    memory: Option<(u64, u64)>,
    swap: Option<(u64, u64)>,
    disks: Vec<Disk>,
    processes: Vec<Process>,
    raw: String,
    incomplete: bool,
    cores: Option<f64>,
    /// How many seconds the clock of the server is ahead.
    clock: Option<i64>,
    reboot: bool,
    failed: Vec<String>,
    /// The server could say which services have failed.
    services: bool,
    /// Mounts by the share of used inodes.
    inodes: Vec<(String, u64)>,
}
struct Disk {
    device: String,
    mount: String,
    /// In KiB, like everything `df -k` and `/proc/meminfo` say.
    used: u64,
    total: u64,
    percent: u64,
}
struct Process {
    pid: String,
    cpu: String,
    mem: String,
    command: String,
}

fn percent(text: &str) -> Option<u64> {
    text.strip_suffix('%')?.parse().ok()
}

fn kib(value: u64) -> String {
    crate::widgets::human_size(value.saturating_mul(1024))
}

#[derive(Debug, PartialEq)]
struct Attention {
    urgent: bool,
    text: String,
    /// What to run to look closer.
    command: Option<String>,
}

/// What the server did not tell, so nothing can be said about it.
fn unread(m: &Metrics) -> Vec<&'static str> {
    [(m.disks.is_empty(), "disks"), (m.memory.is_none(), "memory"), (m.loadavg.is_none() || m.cores.is_none(), "load"), (!m.services, "services")]
        .into_iter().filter_map(|(missing, name)| missing.then_some(name)).collect()
}

/// What an administrator would want to know first, in plain words.
fn attention(m: &Metrics) -> Vec<Attention> {
    let mut out = Vec::new();
    let mut add = |urgent, text: String, command: Option<String>| out.push(Attention { urgent, text, command });
    let quoted = |path: &str| (!path.chars().any(char::is_control)).then(|| format!("'{}'", path.replace('\'', "'\\''")));
    // Read-only images are always full.
    let real = |mount: &str, device: &str| !device.starts_with("/dev/loop") && !mount.starts_with("/snap/") && !device.starts_with("/dev/sr");
    for disk in m.disks.iter().filter(|d| d.percent >= 85 && real(&d.mount, &d.device)) {
        add(disk.percent >= 95, tr!("Disk {} is {} % full: {} left", disk.mount, disk.percent, kib(disk.total.saturating_sub(disk.used))),
            quoted(&disk.mount).map(|path| format!("sudo du -xh --max-depth=2 {path} 2>/dev/null | sort -h | tail -n 20")));
    }
    for (mount, used) in m.inodes.iter().filter(|(mount, used)| *used >= 90 && m.disks.iter().any(|d| d.mount == *mount && real(mount, &d.device))) {
        add(*used >= 97, tr!("Disk {mount} is running out of file entries: {used} % used. New files will fail even with free space", mount, used),
            quoted(mount).map(|path| format!("sudo du -x --inodes --max-depth=2 {path} 2>/dev/null | sort -n | tail -n 20")));
    }
    for service in &m.failed {
        let plain = service.chars().all(|c| c.is_ascii_alphanumeric() || "@._:-\\".contains(c)) && !service.starts_with('-');
        add(true, tr!("Service {service} has failed", service), plain.then(|| format!("systemctl status '{service}'; journalctl -u '{service}' -n 50 --no-pager")));
    }
    if let Some((used, total)) = m.memory.filter(|(used, total)| *total > 0 && used * 100 / total >= 90) {
        add(used * 100 / total >= 96, tr!("Memory is almost full: {} of {} left", kib(total.saturating_sub(used)), kib(total)), Some("ps aux --sort=-%mem | head -n 15".into()));
    }
    if let Some((used, total)) = m.swap.filter(|(used, total)| *total > 0 && used * 100 / total >= 60) {
        add(false, tr!("Swap is in heavy use ({} of {}); the server may be slow", kib(used), kib(total)), None);
    }
    let load = m.loadavg.as_deref().and_then(|l| l.split_whitespace().nth(1)).and_then(|l| l.parse::<f64>().ok());
    if let (Some(load), Some(cores)) = (load, m.cores.filter(|c| *c > 0.0)) {
        if load >= cores * 1.5 {
            add(load >= cores * 4.0, tr!("The server is overloaded: load {load} over 5 minutes with {cores} CPU cores", load, cores), Some("top".into()));
        }
    }
    if let Some(ahead) = m.clock.filter(|ahead| ahead.abs() >= 90) {
        let side = if ahead > 0 { tr("ahead of") } else { tr("behind") };
        add(false, tr!("The clock of the server is {} min {side} this computer; certificates and logs may mislead", (ahead.abs() + 30) / 60, side), Some("timedatectl".into()));
    }
    if m.reboot {
        add(false, tr("Installed updates wait for a restart of the server").into(), Some("cat /var/run/reboot-required.pkgs".into()));
    }
    out.sort_by_key(|a| !a.urgent);
    out
}

/// Which field of a `df -P` line holds the used share.
fn share_field(fields: &[&str]) -> usize {
    (4..fields.len()).find(|i| percent(fields[*i]).is_some() && fields[*i - 3].parse::<u64>().is_ok()).unwrap_or(4)
}

pub fn parse_metrics(text: &str) -> Metrics {
    let mut m = Metrics {
        raw: text.to_owned(),
        ..Default::default()
    };
    let mut section = "";
    let mut bad = false;
    for line in text.lines() {
        if line.starts_with('[') && line.ends_with(']') {
            section = line;
            continue;
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split_whitespace().collect();
        match section {
            "[uptime]" => m.uptime = Some(line.to_owned()),
            "[load]" => {
                if fields.len() >= 3 && fields[..3].iter().all(|s| s.parse::<f64>().is_ok()) {
                    m.loadavg = Some(fields[..3].join(" "));
                } else {
                    bad = true;
                }
            }
            "[mem]" => {
                let values: Vec<_> = fields
                    .iter()
                    .filter_map(|s| s.parse::<u64>().ok())
                    .collect();
                if values.len() == 4 && fields.len() == 4 {
                    m.memory = Some((values[1], values[0]));
                    m.swap = Some((values[3], values[2]));
                } else {
                    bad = true;
                }
            }
            "[disk]" => {
                if line.starts_with("Filesystem") {
                    continue;
                }
                // The name of a device may hold spaces, as network folders do.
                let at = share_field(&fields);
                let numbers = (fields.len() >= 6).then(|| (fields[at - 3].parse(), fields[at - 2].parse(), percent(fields[at])));
                if let Some((Ok(total), Ok(used), Some(percent))) = numbers {
                    m.disks.push(Disk { device: fields[..at - 3].join(" "), total, used, percent, mount: fields[at + 1..].join(" ") });
                } else if numbers.is_none() {
                    bad = true;
                }
            }
            "[inodes]" => {
                let at = share_field(&fields);
                if let Some(used) = fields.get(at).and_then(|p| percent(p)) { m.inodes.push((fields[at + 1..].join(" "), used)); }
            }
            "[cores]" => m.cores = line.parse().ok(),
            "[time]" => m.clock = line.parse::<i64>().ok().map(|there| there - chrono::Utc::now().timestamp()),
            "[reboot]" => m.reboot = line == "yes",
            "[failed]" if line == "-asked" => m.services = true,
            "[failed]" => m.failed.push(line.to_owned()),
            "[process]" => {
                if fields.len() >= 4
                    && fields[0].parse::<u32>().is_ok()
                    && fields[1].parse::<f64>().is_ok()
                    && fields[2].parse::<f64>().is_ok()
                {
                    m.processes.push(Process {
                        pid: fields[0].into(),
                        cpu: fields[1].into(),
                        mem: fields[2].into(),
                        command: fields[3..].join(" "),
                    });
                } else {
                    bad = true;
                }
            }
            _ => bad = true,
        }
    }
    m.incomplete = bad
        || m.uptime.is_none()
        || m.loadavg.is_none()
        || m.memory.is_none()
        || m.disks.is_empty()
        || m.processes.is_empty();
    m
}

pub struct SystemTab {
    pub session_id: u64,
    host: String,
    session: SshSession,
    core: std::sync::Arc<crate::core::Core>,
    profile: String,
    /// What listens on the server; asked only while its list is open.
    ports: Option<Result<Vec<crate::system_ports::Service>, String>>,
    ports_at: Option<Instant>,
    ports_open: bool,
    pending_ports: Option<Receiver<Result<Vec<crate::system_ports::Service>, String>>>,
    metrics: Option<Metrics>,
    dirty: bool,
    last: Option<Instant>,
    pending: Option<Receiver<Result<String, String>>>,
    error: Option<String>,
}
impl SystemTab {
    pub fn new(
        session_id: u64,
        host: String,
        session: SshSession,
        core: std::sync::Arc<crate::core::Core>,
        profile: String,
    ) -> Self {
        Self {
            session_id,
            host,
            session,
            core,
            profile,
            ports: None,
            ports_at: None,
            ports_open: false,
            pending_ports: None,
            metrics: None,
            dirty: true,
            last: None,
            pending: None,
            error: None,
        }
    }
    fn watch_ports(&mut self, ctx: &egui::Context) {
        match self.pending_ports.as_ref().map(Receiver::try_recv) {
            Some(Ok(ports)) => { self.ports = Some(ports); self.pending_ports = None; }
            Some(Err(mpsc::TryRecvError::Disconnected)) => self.pending_ports = None,
            _ => {}
        }
        if !self.ports_open || self.pending_ports.is_some() || self.ports_at.is_some_and(|at| at.elapsed() < Duration::from_secs(10)) { return; }
        self.ports_at = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        self.pending_ports = Some(rx);
        let (session, ctx) = (self.session.clone(), ctx.clone());
        self.core.runtime().spawn(async move {
            let ports = match tokio::time::timeout(Duration::from_secs(20), session.exec(&crate::system_ports::command())).await {
                Ok(Ok(output)) => crate::system_ports::parse(&output.stdout_lossy()),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err(tr("The server did not answer in time.").into()),
            };
            let _ = tx.send(ports);
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        if ui
            .ctx()
            .input(|i| i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true))
        {
            return;
        }
        let t = Tokens::get(ui.ctx());
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    match audit::observe(result, "gui", "system_monitor", file!(), line!()) {
                        Ok(text) => {
                            self.metrics = Some(parse_metrics(&text));
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e),
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.error = Some(tr("Monitor task stopped").into());
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        ui.horizontal(|ui| {
            ui.heading(&self.host);
            if crate::automation::named(ui.add(crate::buttons::Button::icon(crate::icons::ROTATE, tr("Refresh now"))), "system_view.refresh_now").clicked() {
                self.dirty = true;
                self.ports_at = None;
            }
        });
        self.watch_ports(ui.ctx());
        if self.pending.is_none()
            && (self.dirty
                || self
                    .last
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(2)))
        {
            self.dirty = false;
            self.last = Some(Instant::now());
            let (tx, rx) = mpsc::channel();
            self.pending = Some(rx);
            let session = self.session.clone();
            let ctx = ui.ctx().clone();
            self.core.runtime().spawn(async move {
                let result = match tokio::time::timeout(
                    Duration::from_secs(20),
                    session.exec(COMMAND),
                )
                .await
                {
                    Ok(Ok(output)) if output.success() => Ok(output.stdout_lossy()),
                    Ok(Ok(output)) => Err(tr!("Remote command failed: {}", String::from_utf8_lossy(&output.stderr))),
                    Ok(Err(e)) => Err(e.to_string()),
                    Err(_) => Err(tr("Remote monitor timed out").into()),
                };
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        ui.ctx().request_repaint_after(Duration::from_secs(2));
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, crate::i18n::shown(error));
        }
        let Some(m) = &self.metrics else {
            ui.label(tr("Loading metrics…"));
            return;
        };
        let notes = attention(m);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.strong(tr("What needs attention"));
            let missing = unread(m);
            if notes.is_empty() {
                ui.colored_label(t.text_dim, if missing.is_empty() { tr("Nothing: disks, memory and load look fine, and no service has failed.") } else { tr("Nothing in what could be read.") });
            }
            if !missing.is_empty() { crate::automation::problem(&ui.colored_label(t.warning, tr!("Could not be read on this server: {}.", missing.join(", ")))); }
            egui::ScrollArea::vertical().id_salt("system_attention").max_height(150.0).show(ui, |ui| {
                for (index, note) in notes.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(if note.urgent { t.danger } else { t.warning }, "●");
                        crate::automation::text(&ui.label(crate::core::command_risk::display_safe(&note.text)), &format!("system.attention.{}.text", index + 1));
                        if let Some(command) = &note.command {
                            if crate::automation::named(ui.add(crate::buttons::Button::new(crate::icons::COPY, tr("Copy command")).hint(tr!("To look closer in a terminal:\n{command}", command))), &format!("system.attention.{}.copy", index + 1)).clicked() {
                                ui.ctx().copy_text(command.clone());
                            }
                        }
                    });
                }
            }).anchor(ui, "system.attention");
        });
        ui.colored_label(
            t.text_dim,
            m.uptime.as_deref().unwrap_or(tr("Uptime unavailable")),
        );
        ui.label(tr!("CPU load (1 / 5 / 15 min): {}", m.loadavg.as_deref().unwrap_or(tr("unavailable"))));
        for (name, value) in [(tr("Memory"), m.memory), (tr("Swap"), m.swap)] {
            if let Some((used, total)) = value {
                let share = if total > 0 { used as f32 / total as f32 } else { 0.0 };
                usage(ui, &t, name, share, tr!("{} of {}", kib(used), kib(total)));
            } else {
                ui.label(tr!("{name}: unavailable", name));
            }
        }
        ui.heading(tr("Disks"));
        egui::ScrollArea::vertical()
            .id_salt("system_disks")
            .max_height(140.0)
            .show(ui, |ui| {
                for disk in &m.disks {
                    usage(ui, &t, &disk.mount, disk.percent as f32 / 100.0, tr!("{} of {}", kib(disk.used), kib(disk.total)));
                }
            }).anchor(ui, "system.disks");
        let listening = egui::CollapsingHeader::new(tr("Listening ports")).id_salt("system_ports_open").show(ui, |ui| match &self.ports {
            Some(ports) => crate::system_ports::ui(ui, &t, &self.core, self.session_id, &self.profile, ports),
            None => { ui.label(tr("Loading…")); }
        });
        crate::automation::mark(&listening.header_response, "system.ports");
        self.ports_open = listening.openness > 0.0;
        ui.heading(tr("Processes"));
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("system_processes")
                .striped(true)
                .show(ui, |ui| {
                    for h in ["PID", "CPU %", tr("Memory %"), tr("Command")] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for p in &m.processes {
                        ui.label(&p.pid);
                        ui.label(&p.cpu);
                        ui.label(&p.mem);
                        ui.label(&p.command);
                        ui.end_row();
                    }
                });
            if m.incomplete {
                let raw = ui.collapsing(tr("Raw output (some metrics unavailable)"), |ui| {
                    ui.monospace(&m.raw);
                });
                crate::automation::mark(&raw.header_response, "system.raw_output");
            }
        }).anchor(ui, "system.processes");
    }
}
/// A name, a bar and the numbers; the bar turns red when little is left.
fn usage(ui: &mut egui::Ui, t: &Tokens, name: &str, share: f32, numbers: String) {
    ui.horizontal(|ui| {
        ui.add_sized([150.0, ui.spacing().interact_size.y], egui::Label::new(name).truncate());
        let color = if share >= 0.95 { t.danger } else if share >= 0.85 { t.warning } else { t.accent };
        let (r, response) = ui.allocate_exact_size(egui::vec2(180.0, 12.0), egui::Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, name));
        crate::classic::bevel(ui, r, true);
        let inside = r.shrink(2.0);
        ui.painter().rect_filled(inside, 0, t.chrome);
        let filled = inside.width() * share.clamp(0.0, 1.0);
        for x in (0..filled.ceil() as usize).step_by(8) {
            let min = inside.min + egui::vec2(x as f32, 0.0);
            let size = egui::vec2((filled - x as f32).min(6.0), inside.height());
            ui.painter().rect_filled(egui::Rect::from_min_size(min, size), 0, color);
        }
        ui.label(format!("{:.0} % · {numbers}", share * 100.0));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_monitor_sections() {
        let metrics = parse_metrics("[uptime]\nup 2 days\n[load]\n0.10 0.20 0.30\n[mem]\n1000 600 200 50\n[disk]\n/dev/a 100 40 60 40% /\n[process]\n42 12.5 3.0 my command\n");
        assert_eq!(metrics.loadavg.as_deref(), Some("0.10 0.20 0.30"));
        assert_eq!(metrics.memory, Some((600, 1000)));
        assert_eq!(metrics.swap, Some((50, 200)));
        assert_eq!(metrics.disks[0].mount, "/");
        assert_eq!(metrics.processes[0].command, "my command");
    }

    #[test]
    fn only_what_matters_is_pointed_out_the_worst_first() {
        let quiet = parse_metrics("[load]\n0.10 0.20 0.30\n[mem]\n1000 600 200 50\n[disk]\n/dev/a 100 40 60 40% /\n/dev/loop3 100 100 0 100% /snap/core/1\n[cores]\n4\n");
        assert_eq!(attention(&quiet), []);
        assert_eq!(unread(&quiet), ["services"]);
        let share = parse_metrics("[disk]\n//nas/My Files 1000 990 10 99% /mnt/my files\n");
        assert_eq!((share.disks[0].device.as_str(), share.disks[0].mount.as_str(), share.disks[0].percent), ("//nas/My Files", "/mnt/my files", 99));
        assert_eq!(unread(&parse_metrics("[failed]\n-asked\n")), ["disks", "memory", "load"]);
        let m = parse_metrics("[load]\n9.00 8.00 7.00\n[mem]\n1000 970 0 0\n[disk]\n/dev/a 1000000 960000 40000 96% /\n/dev/b 100 88 12 88% /it's\n[inodes]\n/dev/a 100 99 1 99% /\n[cores]\n4\n[time]\n1000\n[reboot]\nyes\n[failed]\nnginx.service\n");
        let notes = attention(&m);
        let texts: Vec<_> = notes.iter().map(|n| (n.urgent, n.text.split(':').next().unwrap())).collect();
        assert_eq!(&texts[..4], &[(true, "Disk / is 96 % full"), (true, "Disk / is running out of file entries"), (true, "Service nginx.service has failed"), (true, "Memory is almost full")]);
        assert_eq!(&texts[4..6], &[(false, "Disk /it's is 88 % full"), (false, "The server is overloaded")]);
        assert!(texts.iter().any(|(_, t)| t.contains("behind this computer")) && texts.iter().any(|(_, t)| t.contains("wait for a restart")));
        assert!(notes[4].command.as_deref().unwrap().contains(r"'/it'\''s'"));
    }
}
