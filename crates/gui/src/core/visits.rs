//! What changed on a server since the person was there last: a short look after the
//! login, compared with the last look of the visit before. Only names and numbers are
//! kept, in the vault: no contents of files. The look repeats while the connection is
//! open, so what the person did in between is not news to them next time.

use std::collections::BTreeMap;
use std::sync::Weak;

use serde::{Deserialize, Serialize};

use super::*;

const AGAIN: Duration = Duration::from_secs(180);
/// The vault is written less often than the server is looked at.
const SAVE: Duration = Duration::from_secs(600);
const PATIENCE: Duration = Duration::from_secs(30);
/// So many looks in a row may fail before nobody looks any more: something hangs there.
const FAILURES: u32 = 2;
/// A disk is worth a word when it moved by so many percent.
const DISK_STEP: i64 = 5;
const DISK_FULL: u8 = 90;

const LOOK: &str = r#"export LC_ALL=C
last=@LAST@
echo '[now]'; date +%s
echo '[boot]'; cat /proc/sys/kernel/random/boot_id 2>/dev/null
# Without the limit a dead network drive would hold up df for good.
limit=; timeout -s KILL 10 true 2>/dev/null && limit='timeout -s KILL 10'
echo '[disk]'; $limit df -Pk 2>/dev/null
echo '[units]'; if command -v systemctl >/dev/null 2>&1; then systemctl show '*.service' -p Id -p ActiveState -p SubState -p UnitFileState -p ActiveEnterTimestampMonotonic 2>/dev/null
elif command -v rc-service >/dev/null 2>&1; then rc-update show default 2>/dev/null | awk '{print $1}' | while read -r s; do
  rc-service "$s" status >/dev/null 2>&1 </dev/null; r=$?
  case $r in 0) a=active;; 32) a=failed;; *) a=inactive;; esac
  # The number of the process is often readable for root only; OpenRC then says "started".
  e=$(sed -n 's/^exec=//p' "/run/openrc/daemons/$s/001" 2>/dev/null)
  [ $r = 0 ] && [ -n "$e" ] && [ "$(id -u)" != 0 ] && ! pgrep -f "${e##*/}" >/dev/null 2>&1 && a=failed
  printf 'Id=%s\nUnitFileState=enabled\nActiveState=%s\nSubState=running\nActiveEnterTimestampMonotonic=%s\n\n' "$s" "$a" "$(stat -c %Y "/run/openrc/started/$s" 2>/dev/null || echo 0)"
done; fi
if [ "$last" -gt 0 ]; then
echo '[files]'
if find / -maxdepth 0 -newermt '@0' >/dev/null 2>&1; then find /etc -xdev -type f -newermt "@$last" 2>/dev/null
else find /etc -xdev -type f -mmin -$((($(date +%s) - last) / 60 + 2)) -exec stat -c '%Y %n' {} + 2>/dev/null | awk -v t="$last" '$1 > t {sub(/^[0-9]* /, ""); print}'; fi | head -n 400
echo '[packages]'
if [ -r /var/log/dpkg.log ]; then awk -v t="$(date -d "@$last" '+%Y-%m-%d %H:%M:%S')" '($1 " " $2) > t && ($3 == "upgrade" || $3 == "install")' /var/log/dpkg.log | wc -l
elif [ -r /var/log/pacman.log ]; then awk -v t="[$(date -d "@$last" '+%Y-%m-%dT%H:%M:%S')" '$1 > t && $2 == "[ALPM]" && ($3 == "installed" || $3 == "upgraded")' /var/log/pacman.log | wc -l
elif [ -r /var/log/apk.log ]; then awk -v t="$(date -d "@$last" '+%Y-%m-%d %H:%M:%S')" '/^Running `/ {on = ($(NF - 1) " " $NF) > t} on && /^\( *[0-9]+\/[0-9]+\) (Installing|Upgrading) / {n++} END {print n + 0}' /var/log/apk.log
elif command -v rpm >/dev/null 2>&1; then rpm -qa --qf '%{INSTALLTIME}\n' 2>/dev/null | awk -v t="$last" '$1 > t' | wc -l; fi
fi
exit 0"#;

/// Files below /etc that change on their own.
const NOISE: &[&str] = &["/etc/mtab", "/etc/resolv.conf", "/etc/adjtime", "/etc/ld.so.cache", "/etc/.pwd.lock", "/etc/.updated", "/etc/cups/subscriptions", "/etc/lvm/archive/", "/etc/lvm/backup/", "/etc/lvm/cache/", "/etc/alternatives/", "/etc/udev/hwdb.bin", "/etc/letsencrypt/csr/", "/etc/letsencrypt/keys/", "/etc/letsencrypt/archive/", "/etc/fake-hwclock.data", "/etc/machine-id", "/etc/.git/", "/etc/.etckeeper", "/etc/apk/world"];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// The clock of the server.
    now: i64,
    /// The clock of this computer at the same moment; 0 in what older versions saved.
    here: i64,
    boot: String,
    /// Used space in percent by mount point.
    disks: BTreeMap<String, u8>,
    /// Running services and when they were started, in microseconds since the boot.
    services: BTreeMap<String, u64>,
    failed: Vec<String>,
    /// Listening TCP ports with the program, where it is known.
    ports: Option<BTreeMap<u16, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// For the one line.
    pub short: String,
    pub details: Vec<String>,
    pub warn: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    /// The last look before this visit, by the clock of this computer.
    pub since: i64,
    pub items: Vec<Item>,
}

#[derive(Default)]
pub(super) struct Visits {
    /// By the id of the profile.
    latest: HashMap<String, Snapshot>,
    news: HashMap<u64, Arc<News>>,
    /// What nobody has read before the connection ended, by the id of the profile.
    unread: HashMap<String, Arc<News>>,
    /// Profiles whose latest snapshot waits for an open vault.
    unsaved: std::collections::HashSet<String>,
}

impl Visits {
    fn add(&mut self, session_id: u64, news: Arc<News>) {
        let all = match self.news.remove(&session_id) {
            None => news,
            Some(before) => {
                let mut items = before.items.clone();
                items.extend(news.items.iter().filter(|item| !before.items.contains(item)).cloned());
                Arc::new(News { since: before.since.min(news.since), items })
            }
        };
        self.news.insert(session_id, all);
    }
}

pub(super) fn secret_id(record_id: &str) -> String { format!("last-visit-of:{record_id}") }

fn sections(output: &str) -> HashMap<&str, Vec<&str>> {
    let mut all: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut name = "";
    for line in output.lines() {
        match line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            Some(section) if ["now", "boot", "disk", "units", "files", "packages"].contains(&section) => { name = section; all.entry(name).or_default(); }
            _ => all.entry(name).or_default().push(line),
        }
    }
    all
}

fn plain(text: &str) -> String { text.chars().filter(|c| !c.is_control()).take(300).collect() }

fn disks(lines: &[&str]) -> BTreeMap<String, u8> {
    lines.iter().skip(1).filter_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let (device, percent) = (*words.first()?, words.get(4)?.strip_suffix('%')?.parse::<u8>().ok()?);
        let mount = words.get(5..)?.join(" ");
        let real = device.starts_with('/') && !device.starts_with("/dev/loop") || device.contains(":/") || !device.contains('/') && words.get(1)?.parse::<u64>().ok()? > 0 && mount == "/";
        let hidden = ["/run", "/dev", "/sys", "/proc", "/snap", "/var/lib/docker/", "/var/lib/containers/", "/var/lib/kubelet/", "/boot/efi"].iter().any(|p| mount.starts_with(p));
        (real && !hidden).then(|| (plain(&mount), percent))
    }).collect()
}

/// Running services that start with the server, and all failed ones.
fn services(lines: &[&str]) -> (BTreeMap<String, u64>, Vec<String>) {
    let (mut running, mut failed) = (BTreeMap::new(), Vec::new());
    for unit in lines.split(|line| line.trim().is_empty()) {
        let value = |name: &str| unit.iter().find_map(|line| line.trim_end().strip_prefix(name)?.strip_prefix('=')).unwrap_or("");
        let id = plain(value("Id").trim_end_matches(".service"));
        if id.is_empty() || ["getty@", "serial-getty@", "user@", "run-"].iter().any(|p| id.starts_with(p)) { continue; }
        if value("ActiveState") == "failed" { failed.push(id); continue; }
        let own = matches!(value("UnitFileState"), "enabled" | "enabled-runtime" | "generated" | "linked");
        if own && value("ActiveState") == "active" && value("SubState") == "running" {
            running.insert(id, value("ActiveEnterTimestampMonotonic").parse().unwrap_or(0));
        }
    }
    failed.sort();
    failed.dedup();
    (running, failed)
}

fn ports(output: &str) -> Option<BTreeMap<u16, String>> {
    let services = crate::system_ports::parse(output).ok()?;
    let local = |address: &str| address.starts_with("127.") || address.contains("::1");
    // Programs pick high numbers by chance; 6010 and up belong to windows forwarded by SSH.
    Some(services.into_iter().filter(|s| s.port < 32768 && !((6010..6100).contains(&s.port) && local(&s.address))).map(|s| (s.port, plain(&s.program))).collect())
}

impl Snapshot {
    fn read(output: &str, ports_output: Option<&str>) -> Option<Self> {
        let all = sections(output);
        let of = |name: &str| all.get(name).map_or(&[][..], Vec::as_slice);
        let (services, failed) = services(of("units"));
        Some(Self {
            now: of("now").first()?.trim().parse().ok()?,
            here: chrono::Utc::now().timestamp(),
            boot: of("boot").first().map(|b| plain(b.trim())).unwrap_or_default(),
            disks: disks(of("disk")), services, failed, ports: ports_output.and_then(ports),
        })
    }
}

/// One thing by name, several by number.
fn named(names: &[String], one: &str, many: &str) -> String {
    match names {
        [a] => format!("{a} {one}"),
        [a, b] => format!("{a} and {b} {one}"),
        all => format!("{} {many}", all.len()),
    }
}

fn compare(old: &Snapshot, new: &Snapshot, output: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut add = |short: String, details: Vec<String>, warn: bool| items.push(Item { short, details, warn });
    let restarted = !old.boot.is_empty() && !new.boot.is_empty() && old.boot != new.boot;
    if restarted { add("the server was restarted".into(), vec!["The server was restarted.".into()], false); }
    let failed: Vec<String> = new.failed.iter().filter(|name| !old.failed.contains(name)).cloned().collect();
    if !failed.is_empty() { add(named(&failed, "failed", "services failed"), failed.iter().map(|n| format!("Service {n} failed.")).collect(), true); }
    let stopped: Vec<String> = old.services.keys().filter(|name| !new.services.contains_key(*name) && !new.failed.contains(name)).cloned().collect();
    if !stopped.is_empty() { add(named(&stopped, "not running any more", "services not running any more"), stopped.iter().map(|n| format!("Service {n} does not run any more.")).collect(), true); }
    for (mount, now) in &new.disks {
        let Some(before) = old.disks.get(mount) else { continue };
        let step = i64::from(*now) - i64::from(*before);
        let filled = *now >= DISK_FULL && *before < DISK_FULL;
        if step.abs() >= DISK_STEP || filled { add(format!("disk {mount} {before} → {now} %"), vec![format!("Disk {mount}: {before} % was used, now {now} %.")], step > 0 && *now >= DISK_FULL); }
    }
    if !restarted {
        let again: Vec<String> = new.services.iter().filter(|(name, start)| old.services.get(*name).is_some_and(|before| *before != 0 && before != *start)).map(|(name, _)| name.clone()).collect();
        if !again.is_empty() { add(named(&again, "restarted", "services restarted"), again.iter().map(|n| format!("Service {n} was restarted.")).collect(), false); }
    }
    if !old.services.is_empty() {
        let started: Vec<String> = new.services.keys().filter(|name| !old.services.contains_key(*name)).cloned().collect();
        if !started.is_empty() { add(named(&started, "started", "services started"), started.iter().map(|n| format!("Service {n} runs now.")).collect(), false); }
    }
    let all = sections(output);
    let of = |name: &str| all.get(name).map_or(&[][..], Vec::as_slice);
    let files: Vec<String> = of("files").iter().map(|f| plain(f.trim_end())).filter(|f| {
        let name = f.rsplit('/').next().unwrap_or("");
        f.starts_with('/') && !NOISE.iter().any(|n| f.starts_with(n)) && !name.ends_with('-') && !name.ends_with('~') && !name.ends_with(".swp") && !name.ends_with(".lock")
    }).collect();
    if !files.is_empty() {
        let names: Vec<String> = files.iter().map(|f| f.rsplit('/').next().unwrap_or(f).to_owned()).collect();
        add(named(&names, "changed", "settings files changed"), files.iter().map(|f| format!("{f} changed.")).collect(), false);
    }
    if let (Some(before), Some(now)) = (&old.ports, &new.ports) {
        let say = |(port, program): (&u16, &String)| if program.is_empty() { port.to_string() } else { format!("{port} ({program})") };
        let opened: Vec<String> = now.iter().filter(|(port, _)| !before.contains_key(port)).map(say).collect();
        let closed: Vec<String> = before.iter().filter(|(port, _)| !now.contains_key(port)).map(say).collect();
        match opened.as_slice() {
            [] => {}
            [one] => add(format!("new port {one}"), vec![format!("Port {one} listens now.")], false),
            many => add(format!("{} new ports", many.len()), many.iter().map(|p| format!("Port {p} listens now.")).collect(), false),
        }
        match closed.as_slice() {
            [] => {}
            [one] => add(format!("port {one} closed"), vec![format!("Nothing listens on port {one} any more.")], false),
            many => add(format!("{} ports closed", many.len()), many.iter().map(|p| format!("Nothing listens on port {p} any more.")).collect(), false),
        }
    }
    if let Some(count) = of("packages").first().and_then(|n| n.trim().parse::<u32>().ok()).filter(|n| *n > 0) {
        let text = if count == 1 { "1 package installed or updated".to_owned() } else { format!("{count} packages installed or updated") };
        add(text.clone(), vec![format!("{text}.")], false);
    }
    items
}

impl Core {
    pub fn news_since_last_visit(&self, session_id: u64) -> Option<Arc<News>> { lock(&self.visits).news.get(&session_id).cloned() }

    #[cfg(test)]
    pub(crate) fn knows_visits(&self) -> bool { !lock(&self.visits).latest.is_empty() }

    #[cfg(test)]
    pub(crate) fn forget_visits_in_memory(&self) { lock(&self.visits).latest.clear(); }

    pub fn dismiss_news(&self, session_id: u64) { lock(&self.visits).news.remove(&session_id); }

    pub(super) fn forget_visits(&self, profile_id: &str) {
        {
            let mut visits = lock(&self.visits);
            visits.latest.remove(profile_id);
            visits.unread.remove(profile_id);
            visits.unsaved.remove(profile_id);
        }
        let _ = self.with_vault(|v| v.delete_secret(&secret_id(profile_id)).map_err(vault_error));
    }

    /// Look at the server now and as long as the connection is open.
    pub(super) fn watch_visit(&self, live: &Arc<LiveSession>) {
        if live.profile_id.is_none() || !self.app_settings().visit_summary { return; }
        // The test server is this computer; only a test about visits looks at it.
        #[cfg(test)]
        if lock(&self.visit_script).is_none() { return; }
        let (core, live) = (lock(&self.self_ref).clone(), Arc::downgrade(live));
        self.rt.spawn(async move { look_again(core, live).await; });
    }

    async fn look(&self, live: &LiveSession, id: &str, last: i64) -> Option<(Snapshot, String)> {
        #[cfg(test)]
        let script = lock(&self.visit_script).clone().unwrap_or_else(|| LOOK.to_owned());
        #[cfg(not(test))]
        let script = LOOK;
        let command = oxideterm_parts::shell::encoded_posix_shell_command(&script.replace("\r\n", "\n").replace("@LAST@", &last.to_string()));
        let run = async |command: &str| match tokio::time::timeout(PATIENCE, live.session.exec(command)).await {
            Ok(Ok(output)) => Some(output.stdout_lossy()),
            _ => None,
        };
        let output = run(&command).await?;
        let ports = run(&crate::system_ports::command()).await;
        let snapshot = Snapshot::read(&output, ports.as_deref())?;
        lock(&self.visits).latest.insert(id.to_owned(), snapshot.clone());
        Some((snapshot, output))
    }

    fn save_visit(&self, id: &str) {
        let Some(snapshot) = lock(&self.visits).latest.get(id).cloned() else { return };
        let Ok(bytes) = serde_json::to_vec(&snapshot) else { return };
        // While the vault is locked the snapshot stays in memory.
        let saved = self.with_vault(|v| v.put_secret(&secret_id(id), "last visit", &bytes).map_err(vault_error)).is_ok();
        let mut visits = lock(&self.visits);
        if saved { visits.unsaved.remove(id); } else { visits.unsaved.insert(id.to_owned()); }
    }

    /// The vault is open again.
    pub(super) fn save_waiting_visits(&self) {
        let waiting: Vec<String> = lock(&self.visits).unsaved.iter().cloned().collect();
        for id in waiting { self.save_visit(&id); }
    }

    fn last_visit(&self, id: &str) -> Option<Snapshot> {
        if let Some(snapshot) = lock(&self.visits).latest.get(id) { return Some(snapshot.clone()); }
        let secret = self.with_vault(|v| v.get_secret(&secret_id(id)).map_err(vault_error)).ok()?;
        serde_json::from_slice(&secret.payload.0).ok()
    }

    /// The end of a visit: what the person did until now is known to them.
    pub(super) async fn end_visit(&self, live: &LiveSession) {
        let unread = lock(&self.visits).news.remove(&live.id);
        let Some(id) = &live.profile_id else { return };
        let on = self.app_settings().visit_summary;
        if let Some(unread) = unread.filter(|_| on) {
            // After a lost connection the new one can be there already.
            let next = self.sessions().iter().find(|other| other.id != live.id && other.profile_id.as_ref() == Some(id)).map(|other| other.id);
            let mut visits = lock(&self.visits);
            if let Some(next) = next { visits.add(next, unread); } else { visits.unread.insert(id.clone(), unread); }
        }
        if !lock(&self.visits).latest.contains_key(id) { return; }
        // Changed files and packages are not asked for: they take long and are news to nobody.
        if on && !live.session.is_closed() { let _ = tokio::time::timeout(Duration::from_secs(1), self.look(live, id, 0)).await; }
        self.save_visit(id);
    }
}

async fn look_again(core: Weak<Core>, live: Weak<LiveSession>) {
    let mut first = true;
    let mut failed = 0;
    let mut saved = Instant::now();
    if let (Some(core), Some(live)) = (core.upgrade(), live.upgrade()) {
        let mut visits = lock(&core.visits);
        if let Some(unread) = live.profile_id.as_ref().and_then(|id| visits.unread.remove(id)) { visits.add(live.id, unread); }
    }
    loop {
        if core.upgrade().is_some_and(|core| core.app_settings().visit_summary) {
            let (Some(core), Some(live)) = (core.upgrade(), live.upgrade()) else { return };
            if live.closing.load(Ordering::Acquire) || live.session.is_closed() { return; }
            let Some(id) = live.profile_id.clone() else { return };
            let old = if first { core.last_visit(&id) } else { None };
            let last = old.as_ref().map_or(0, |old| old.now);
            if let Some((new, output)) = core.look(&live, &id, last).await {
                failed = 0;
                if let Some(old) = old {
                    let items = compare(&old, &new, &output);
                    if !items.is_empty() {
                        lock(&core.visits).add(live.id, Arc::new(News { since: if old.here > 0 { old.here } else { old.now }, items }));
                        core.notify(UiEvent::Changed);
                    }
                }
                if first || saved.elapsed() >= SAVE { core.save_visit(&id); saved = Instant::now(); }
                first = false;
            } else {
                failed += 1;
                if failed >= FAILURES { return; }
            }
        }
        tokio::time::sleep(AGAIN).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = "[now]\n1000\n[boot]\nabc\n[disk]\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100 62 38 62% /\ntmpfs 10 9 1 90% /run\n/dev/sdb1 100 10 90 10% /srv/my data\n[units]\nId=nginx.service\nActiveState=active\nSubState=running\nUnitFileState=enabled\nActiveEnterTimestampMonotonic=5\n\nId=mysql.service\nActiveState=active\nSubState=running\nUnitFileState=enabled\nActiveEnterTimestampMonotonic=6\n\nId=polkit.service\nActiveState=active\nSubState=running\nUnitFileState=static\nActiveEnterTimestampMonotonic=6\n";
    const AFTER: &str = "[now]\n2000\n[boot]\nabc\n[disk]\nFilesystem 1024-blocks Used Available Capacity Mounted on\n/dev/sda1 100 81 19 81% /\ntmpfs 10 1 1 9% /run\n/dev/sdb1 100 12 88 12% /srv/my data\n[units]\nId=nginx.service\nActiveState=active\nSubState=running\nUnitFileState=enabled\nActiveEnterTimestampMonotonic=9\n\nId=mysql.service\nActiveState=failed\nSubState=failed\nUnitFileState=enabled\nActiveEnterTimestampMonotonic=6\n[files]\n/etc/nginx/nginx.conf\n/etc/passwd-\n/etc/ld.so.cache\n[packages]\n0\n";

    fn seen(text: &str, ports: &[(u16, &str)]) -> Snapshot {
        Snapshot { ports: Some(ports.iter().map(|(p, n)| (*p, (*n).to_owned())).collect()), ..Snapshot::read(text, None).unwrap() }
    }

    #[test]
    fn what_changed_is_said_in_a_few_words() {
        let (old, new) = (seen(BEFORE, &[(80, "nginx"), (3306, "")]), seen(AFTER, &[(80, "nginx"), (9000, "python3")]));
        assert_eq!(old.disks.keys().collect::<Vec<_>>(), ["/", "/srv/my data"]);
        assert!(!old.services.contains_key("polkit"));
        let items = compare(&old, &new, AFTER);
        assert_eq!(items.iter().map(|i| i.short.as_str()).collect::<Vec<_>>(), ["mysql failed", "disk / 62 → 81 %", "nginx restarted", "nginx.conf changed", "new port 9000 (python3)", "port 3306 closed"]);
        assert_eq!(items[3].details, ["/etc/nginx/nginx.conf changed."]);
        assert!(items[0].warn && !items[1].warn);
        assert!(compare(&new, &new, "").is_empty(), "nothing changed, nothing is said");
    }

    #[test]
    fn unread_news_and_later_news_become_one() {
        let item = |short: &str| Item { short: short.into(), details: vec![], warn: false };
        let mut visits = Visits::default();
        visits.add(7, Arc::new(News { since: 100, items: vec![item("a"), item("b")] }));
        visits.add(7, Arc::new(News { since: 200, items: vec![item("b"), item("c")] }));
        assert_eq!(*visits.news[&7], News { since: 100, items: vec![item("a"), item("b"), item("c")] });
    }

    #[test]
    fn after_a_restart_of_the_server_its_services_are_not_news() {
        let old = seen(BEFORE, &[]);
        let new = Snapshot { boot: "def".into(), services: old.services.iter().map(|(n, s)| (n.clone(), s + 1)).collect(), ..old.clone() };
        assert_eq!(compare(&old, &new, "").iter().map(|i| i.short.as_str()).collect::<Vec<_>>(), ["the server was restarted"]);
        assert_eq!(serde_json::from_slice::<Snapshot>(&serde_json::to_vec(&old).unwrap()).unwrap(), old);
    }
}
