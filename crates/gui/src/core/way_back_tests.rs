//! The way back against a stand-in for a Linux server: its settings are files below a
//! folder, and the programs that change the firewall, services and the network are small
//! scripts that write into the same folder. The shell and the scripts of Shibboleet are real.

use super::tests::{core as new_core, profile};
use super::way_back::{Check, Phase, Refusal};
use super::*;

const TOOLS: &[(&str, &str)] = &[
    ("iptables", "echo 'iptables v1.8.9 (legacy)'"),
    ("iptables-save", "cat \"$r/rules\""),
    ("iptables-restore", "cat >\"$r/rules.new\" && mv \"$r/rules.new\" \"$r/rules\""),
    ("sshd", "cat \"$r/sshd-says\" >&2 2>/dev/null"),
    ("systemctl", r#"verb=$1; for unit; do :; done; u="$r/units/$unit"
case $verb in
  is-enabled) cat "$u.enabled" 2>/dev/null || { echo not-found; exit 1; };;
  is-active) cat "$u.active" 2>/dev/null || { echo inactive; exit 3; };;
  start|restart) echo "$verb $unit" >>"$r/log"; echo active >"$u.active";;
  stop) echo "$verb $unit" >>"$r/log"; echo inactive >"$u.active";;
  enable) echo enabled >"$u.enabled";;
  disable) echo disabled >"$u.enabled";;
  show) case "$*" in *"-p Id "*) [ "$unit" = sshd.service ] && unit=ssh.service; echo "$unit";; *) echo 0;; esac;;
esac"#),
    ("ip", r#"n="$r/net"
case "$*" in
  "-o link show up") cat "$n/links";;
  "-o link show up dev "*) grep ": $6: " "$n/links";;
  "link set "*) echo "2: $3: <UP>" >>"$n/links";;
  "-o addr show") cat "$n/addresses";;
  "-o addr show dev "*) grep ": $5 " "$n/addresses";;
  "addr add "*) echo "2: $5    inet $3 scope global $5" >>"$n/addresses";;
  "-4 -o route show") cat "$n/routes";;
  "-4 route del "*) shift 3; grep -Fxv -- "$*" "$n/routes" >"$n/routes.new"; mv "$n/routes.new" "$n/routes";;
  "-4 route replace "*) shift 3; echo "$*" >>"$n/routes";;
esac"#),
];

pub(crate) const RULES: &str = "*filter\n:INPUT ACCEPT [10:200]\n:FORWARD ACCEPT [0:0]\n:OUTPUT ACCEPT [0:0]\n-A INPUT -p tcp --dport 22 -j ACCEPT\nCOMMIT\n";

/// The files of a small server below `root`.
pub(crate) fn furnish(root: &Path) {
    for folder in ["run/systemd/system", "root", "etc/ssh/sshd_config.d", "etc/ufw", "usr/sbin", "units", "net"] { std::fs::create_dir_all(root.join(folder)).unwrap(); }
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
    for (name, body) in TOOLS {
        write(&format!("usr/sbin/{name}"), &format!("#!/bin/sh\nr=${{0%/usr/sbin/*}}\n{body}\n").replace("\r\n", "\n"));
        #[cfg(unix)]
        std::fs::set_permissions(root.join("usr/sbin").join(name), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    write("etc/ssh/sshd_config", "Port 22\n");
    write("etc/ufw/ufw.conf", "ENABLED=no\n");
    write("rules", RULES);
    write("sshd-says", "");
    write("log", "");
    for (unit, active, enabled) in [("ssh.service", "active", "enabled"), ("ufw.service", "inactive", "disabled")] {
        write(&format!("units/{unit}.active"), &format!("{active}\n"));
        write(&format!("units/{unit}.enabled"), &format!("{enabled}\n"));
    }
    write("net/links", "1: lo: <UP>\n2: eth0: <UP>\n");
    write("net/addresses", "1: lo    inet 127.0.0.1/8 scope host lo\n2: eth0    inet 10.0.0.5/24 scope global eth0\n");
    write("net/routes", "default via 10.0.0.1 dev eth0\n10.0.0.0/24 dev eth0 proto kernel scope link\n");
}

struct Server {
    dir: tempfile::TempDir,
    core: Arc<Core>,
    rt: tokio::runtime::Runtime,
    live: Arc<LiveSession>,
    _events: std::sync::mpsc::Receiver<UiEvent>,
    _sudo: MutexGuard<'static, ()>,
}

impl Server {
    fn new() -> Option<Self> {
        if !ssh_transport::testing::shell_available() { return None; }
        let (dir, core, events, rt) = new_core();
        core.unlock(b"way-back-tests").unwrap();
        let home = dir.path().join("server");
        std::fs::create_dir(&home).unwrap();
        let sudo = ssh_transport::testing::install_sudo(&home);
        furnish(&home.join("box"));
        core.put_way_back_below(&home.join("box"));
        let mut p = profile("site");
        p.port = rt.block_on(ssh_transport::testing::spawn_shell_server(&home));
        core.save_profile(p, Some(ssh_transport::testing::PASSWORD), None).unwrap();
        let live = rt.block_on(core.login("site", Some(HostKeyPolicy::TrustOnFirstUse))).unwrap();
        Some(Self { dir, core, rt, live, _events: events, _sudo: sudo })
    }

    fn path(&self, name: &str) -> PathBuf { self.dir.path().join("server/box").join(name) }
    fn read(&self, name: &str) -> String { std::fs::read_to_string(self.path(name)).unwrap_or_default().replace("\r\n", "\n") }
    fn write(&self, name: &str, text: &str) { std::fs::write(self.path(name), text).unwrap(); }

    fn open(&self, seconds: u64) -> Result<Vec<String>, Refusal> {
        self.rt.block_on(self.core.open_way_back(self.live.id, Duration::from_secs(seconds), Some(ssh_transport::testing::SUDO_PASSWORD.to_owned().into())))
    }

    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(45);
        while !done(self) {
            assert!(Instant::now() < end, "waited too long for {what}: {:?}", self.core.way_back("site"));
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[test]
fn the_server_puts_everything_back_on_its_own() {
    let Some(s) = Server::new() else { return };
    assert_eq!(s.open(4), Ok(vec![]));
    assert!(!s.core.offers_way_back(s.live.id, "site"), "one is enough");
    s.write("etc/ssh/sshd_config", "Port 2222\n");
    s.write("etc/ssh/sshd_config.d/new.conf", "PasswordAuthentication no\n");
    s.write("etc/ufw/ufw.conf", "ENABLED=yes\n");
    s.write("rules", "*filter\n:INPUT DROP [0:0]\nCOMMIT\n");
    s.write("units/ssh.service.active", "inactive\n");
    s.write("units/ufw.service.active", "active\n");
    s.write("units/ufw.service.enabled", "enabled\n");
    s.write("net/links", "1: lo: <UP>\n");
    s.write("net/addresses", "1: lo    inet 127.0.0.1/8 scope host lo\n");
    s.write("net/routes", "blackhole 0.0.0.0/1\n");
    // Nobody is connected any more; the clock runs on the server.
    s.core.close_way_back("site");
    s.rt.block_on(s.core.close_session(s.live.id)).unwrap();
    let state = |s: &Server| std::fs::read_dir(s.path("run")).unwrap().flatten().find_map(|e| std::fs::read_to_string(e.path().join("state")).ok()).unwrap_or_default();
    s.until("the server", |s| state(s).trim() == "undone");
    let log = s.read("log");
    assert!(log.contains("start ssh.service") && !log.contains("restart"), "started once, with the old settings: {log}");

    assert_eq!(s.read("etc/ssh/sshd_config"), "Port 22\n");
    assert!(!s.path("etc/ssh/sshd_config.d/new.conf").exists());
    assert_eq!(s.read("etc/ufw/ufw.conf"), "ENABLED=no\n");
    assert_eq!(s.read("rules"), RULES);
    assert_eq!((s.read("units/ssh.service.active"), s.read("units/ufw.service.active"), s.read("units/ufw.service.enabled")), ("active\n".into(), "inactive\n".into(), "disabled\n".into()));
    assert!(s.read("net/links").contains("eth0") && s.read("net/addresses").contains("10.0.0.5/24"));
    assert_eq!(s.read("net/routes"), "default via 10.0.0.1 dev eth0\n");
    let kept = std::fs::read_dir(s.path("root")).unwrap().next().expect("what the person wrote is kept").unwrap().path();
    assert_eq!(std::fs::read_to_string(kept.join("etc/ssh/sshd_config")).unwrap(), "Port 2222\n");
}

#[test]
fn kept_changes_stay_and_undo_does_not_wait() {
    let Some(s) = Server::new() else { return };
    let wrong = s.rt.block_on(s.core.open_way_back(s.live.id, Duration::from_secs(60), Some("mistyped".to_owned().into())));
    assert!(matches!(wrong, Err(Refusal::Password(Some(_)))), "{wrong:?}");
    assert_eq!(std::fs::read_to_string(s.dir.path().join("server/bin/sudo-tries")).unwrap().lines().count(), 1, "one mistake is one try");
    assert_eq!(s.rt.block_on(s.core.open_way_back(s.live.id, Duration::from_secs(60), None)), Err(Refusal::Password(None)));

    s.write("sshd-says", "line 3: Bad configuration option: Prot\n");
    let notes = s.open(60).unwrap();
    assert!(notes.iter().any(|note| note.contains("Bad configuration option")), "{notes:?}");
    s.until("the first check", |s| s.core.way_back("site").is_some_and(|way| way.check == Check::Works));
    s.write("etc/ssh/sshd_config", "Port 2222\n");
    let before = s.core.way_back("site").unwrap().left;
    s.rt.block_on(s.core.extend_way_back("site"));
    s.until("more time", |s| s.core.way_back("site").is_some_and(|way| way.left > before + Duration::from_secs(200)));
    s.rt.block_on(s.core.keep_way_back("site", false));
    assert!(s.core.way_back("site").is_none(), "{:?}", s.core.way_back("site"));
    assert_eq!(s.read("etc/ssh/sshd_config"), "Port 2222\n");
    let folder = std::fs::read_dir(s.path("run")).unwrap().flatten().map(|e| e.path()).find(|p| p.join("state").exists()).unwrap();
    assert_eq!(std::fs::read_to_string(folder.join("state")).unwrap().trim(), "kept");

    s.write("sshd-says", "");
    // The answer to Keep can get lost; the server is still asked and believed.
    s.open(300).unwrap();
    let folder = std::fs::read_dir(s.path("run")).unwrap().flatten().map(|e| e.path()).find(|p| std::fs::read_to_string(p.join("state")).is_ok_and(|state| state.trim() == "open")).unwrap();
    std::fs::write(folder.join("say/keep"), "").unwrap();
    s.until("the word of the server", |s| s.core.way_back("site").is_none());

    s.open(300).unwrap();
    s.write("rules", "");
    s.write("etc/ssh/sshd_config", "Port 3333\n");
    s.rt.block_on(s.core.undo_way_back("site"));
    s.until("the undo", |s| matches!(s.core.way_back("site"), Some(way) if matches!(way.phase, Phase::Restored(_))));
    assert_eq!(s.read("rules"), RULES);
    let Phase::Restored(done) = s.core.way_back("site").unwrap().phase else { unreachable!() };
    assert!(done.iter().any(|line| line.contains("firewall rules")), "{done:?}");
    assert_eq!(s.read("etc/ssh/sshd_config"), "Port 2222\n", "only what changed since then is undone");
    assert_eq!(s.read("log"), "restart ssh.service\n", "one service, also when it has two names");
    assert!(s.core.offers_way_back(s.live.id, "site"));
    s.core.decline_way_back(s.live.id);
    assert!(!s.core.offers_way_back(s.live.id, "site"));
}
