// temporary: opens ways back on a real Linux server in a virtual machine
use brossh_gui::core::{Core, way_back::{Phase, Refusal}};
use brossh_gui::paths::Paths;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;
const STATE: &str = r#"sha256sum /etc/ssh/sshd_config /etc/ssh/sshd_config.d/* /etc/netplan/* 2>/dev/null; stat -c '%n %a %U %G' /etc/ssh/sshd_config /etc/netplan /etc/netplan/*; iptables-save | sed -e '/^#/d' -e 's/\[.*\]//'; ip6tables-save | sed -e '/^#/d' -e 's/\[.*\]//'; ip -4 -o addr | sed 's/valid_lft.*//'; ip -4 route; for s in ssh.service sshd.service ssh.socket systemd-networkd NetworkManager ufw nftables firewalld; do echo $s $(systemctl is-active $s) $(systemctl is-enabled $s); done 2>/dev/null; rc-update show 2>/dev/null; for s in sshd ufw iptables; do rc-service $s status 2>/dev/null; done; nft list ruleset 2>/dev/null | sed -e 's/packets [0-9]* bytes [0-9]*//' -e 's/ *$//' | cksum; ufw status verbose 2>/dev/null; sha256sum /etc/ufw/*.rules /etc/ufw/ufw.conf 2>/dev/null; firewall-cmd --list-all 2>/dev/null; firewall-cmd --permanent --list-all 2>/dev/null; nmcli -t -f NAME,DEVICE con show --active 2>/dev/null; cksum /etc/NetworkManager/system-connections/* 2>/dev/null"#;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (vm, port, only) = (a[1].clone(), a[2].parse::<u16>().unwrap(), a[3..].to_vec());
    let pw = std::fs::read_to_string(format!("{vm}/pw")).unwrap();
    let root = |c: &str| { let o = std::process::Command::new("C:/Program Files/Git/usr/bin/ssh.exe").current_dir(&vm).args(["-i", "key", "-p", &port.to_string(), "-o", "StrictHostKeyChecking=no", "-o", &format!("UserKnownHostsFile=kh{port}"), "-o", "ConnectTimeout=8", "-o", "BatchMode=yes", "-o", "LogLevel=ERROR", "root@127.0.0.1", c]).output().unwrap(); format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)) };
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let dir = std::path::PathBuf::from(format!("{vm}/data-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, _rx) = std::sync::mpsc::channel();
    let core = Core::new(Paths::under(&dir), rt.handle().clone(), tx).unwrap();
    core.unlock(b"vm-check").unwrap();
    core.save_profile(vault_core::Profile { certificate: None, name: "box".into(), host: "127.0.0.1".into(), port, user: "admin".into(), auth_method: vault_core::AuthMethod::Password, secret_id: None, forwarding: vec![], terminal: Default::default() }, Some(&pw), None).unwrap();
    let nic = root("ip -o route get 10.0.2.2 | sed 's/.*dev //;s/ .*//'").trim().to_owned();
    println!("nic {nic}");
    // name, what breaks it (as root), what the person does
    let bad = format!("printf 'network:\\n  version: 2\\n  ethernets:\\n    {nic}:\\n      dhcp4: false\\n      addresses: [192.168.77.5/24]\\n' > /etc/netplan/90-new.yaml; chmod 600 /etc/netplan/90-new.yaml; sed -i 's/dhcp4: true/dhcp4: false/' /etc/netplan/50-cloud-init.yaml; netplan apply");
    let link = format!("ip link set {nic} down");
    let flush = format!("ip route del default; ip addr flush dev {nic}");
    let s = root("[ -e /etc/init.d/sshd ] && [ ! -d /run/systemd/system ] && echo sshd || { systemctl cat ssh.service >/dev/null 2>&1 && echo ssh || echo sshd; }").trim().to_owned();
    let restart = root("[ -d /run/systemd/system ] && echo systemctl || echo rc").trim() == "rc";
    let ctl = |verb: &str| if restart { format!("rc-service {s} {verb}") } else { format!("systemctl {verb} {s}") };
    let edit = |line: &str| format!("echo '{line}' >> /etc/ssh/sshd_config; {}", ctl("restart"));
    // name, set up before, what breaks it, what the person does
    let all: Vec<(&str, &str, String, &str)> = vec![
        ("port", "", edit("Port 2222"), "undo"),
        ("masked", "", if restart { "rc-update del sshd; rc-service sshd stop".into() } else { format!("systemctl disable --now {s}; systemctl mask {s}") }, "wait"),
        ("killed", "", "pkill -9 -f 'sshd.*listener|/usr/sbin/sshd -D|/usr/sbin/sshd$'".into(), "wait"),
        ("drop", "", "iptables -P INPUT DROP; iptables -P OUTPUT DROP".into(), "wait"),
        ("rule", "", "iptables -I INPUT -p tcp --dport 22 -j DROP".into(), "wait"),
        ("netplan", "", bad.clone(), "wait"),
        ("link", "", link.clone(), "wait"),
        ("flush", "", flush.clone(), "wait"),
        ("broken", "", edit("Nonsense yes"), "wait"),
        ("allow", "", edit("AllowUsers nobody"), "undo"),
        ("ufwon", "ufw --force reset >/dev/null; rm -f /etc/ufw/*.2*", "ufw default deny incoming; ufw --force enable".into(), "wait"),
        ("ufwdel", "ufw --force reset >/dev/null; rm -f /etc/ufw/*.2*; ufw allow 22/tcp; ufw limit 80/tcp; ufw --force enable", "ufw delete allow 22/tcp; ufw deny 22/tcp".into(), "wait"),
        ("ufwreset", "ufw allow 22/tcp; ufw --force enable", "ufw --force reset; ufw default deny incoming; ufw --force enable".into(), "undo"),
        ("ufwoff", "ufw allow 22/tcp; ufw --force enable", "ufw --force disable".into(), "undo"),
        ("nft", "ufw --force disable >/dev/null 2>&1", "nft add table inet guard; nft add chain inet guard input '{ type filter hook input priority 0 ; policy drop ; }'".into(), "wait"),
        ("nftconf", "", "printf 'flush ruleset\ntable inet filter {\n chain input {\n type filter hook input priority 0; policy drop;\n }\n}\n' > /etc/nftables.conf; systemctl enable --now nftables; nft -f /etc/nftables.conf".into(), "wait"),
        ("nftown", "nft add table ip mine; nft add chain ip mine pre '{ type filter hook prerouting priority 5 ; }'; nft add rule ip mine pre tcp dport 81 counter drop", "nft flush ruleset; nft add table ip mine; nft add chain ip mine input '{ type filter hook input priority 0 ; policy drop ; }'".into(), "wait"),
        ("fwd", "", "firewall-cmd --permanent --remove-service=ssh; firewall-cmd --reload".into(), "wait"),
        ("fwdrun", "firewall-cmd --add-port=8081/tcp", "firewall-cmd --remove-service=ssh".into(), "wait"),
        ("fwdpanic", "", "firewall-cmd --panic-on".into(), "wait"),
        ("fwdstop", "", "systemctl disable --now firewalld".into(), "undo"),
        ("nmdown", "", format!("nmcli device disconnect {nic}"), "wait"),
        ("nmstatic", "", format!("C=$(nmcli -g GENERAL.CONNECTION device show {nic}); nmcli con mod \"$C\" ipv4.method manual ipv4.addresses 192.168.77.5/24 ipv6.method disabled; nmcli con up \"$C\""), "wait"),
        ("netstop", "", "systemctl stop systemd-networkd.socket systemd-networkd; ip addr flush dev eth0; ip addr flush dev ens3".into(), "wait"),
        ("gone", "", "iptables -P INPUT DROP".into(), "gone"),
        ("more", "", "iptables -A INPUT -p tcp --dport 9998 -j DROP".into(), "more"),
        ("keep", "", "iptables -A INPUT -p tcp --dport 9999 -j DROP".into(), "keep"),
    ];
    let mut first = true;
    for (name, setup, change, act) in all.iter().filter(|(n, ..)| only.iter().any(|o| o == n)) {
        println!("\n=== {name}: {act}");
        if !setup.is_empty() { println!("set up: {}", root(setup).trim().replace('\n', " | ")); }
        let before = root(STATE);
        let live = match rt.block_on(core.login("box", Some(ssh_transport::HostKeyPolicy::TrustOnFirstUse))) { Ok(l) => l, Err(e) => { println!("LOGIN FAILED {e}"); continue } };
        let saved = port == 18032;
        if first { first = false;
            println!("no password -> {:?}", rt.block_on(core.open_way_back(live.id, Duration::from_secs(25), None)));
            let r = rt.block_on(core.open_way_back(live.id, Duration::from_secs(25), Some(Zeroizing::new("wrong".into()))));
            println!("wrong password -> {r:?} {}", matches!(r, Err(Refusal::Password(Some(_)))));
            if saved { core.set_sudo_password("box", &pw).unwrap(); }
        }
        let start = Instant::now();
        let opened = rt.block_on(core.open_way_back(live.id, Duration::from_secs(25), (!saved).then(|| Zeroizing::new(pw.clone()))));
        println!("opened in {:.1}s {opened:?}", start.elapsed().as_secs_f32());
        if opened.is_err() { rt.block_on(core.close_session(live.id)).ok(); continue; }
        let _ = root(&format!("(sleep 1; {change}) >/root/change.log 2>&1 </dev/null & exit 0"));
        std::thread::sleep(Duration::from_secs(6));
        let mut last = String::new();
        let mut told = false;
        if *act == "gone" { rt.block_on(core.close_session(live.id)).ok(); core.close_way_back("box"); std::thread::sleep(Duration::from_secs(32)); }
        while let Some(v) = core.way_back("box") {
            let now = format!("{:?} {:?} problem={:?}", v.phase, v.check, v.problem);
            if now != last { println!("{:5.1}s left {:3} {now}", start.elapsed().as_secs_f32(), v.left.as_secs()); last = now; }
            if matches!(v.phase, Phase::Restored(_) | Phase::Lost(_)) { break; }
            if start.elapsed() > Duration::from_secs(13) && !told { told = true; match *act {
                "undo" => { rt.block_on(core.keep_way_back("box", false)); println!("keep without a new connection: still open = {}", core.way_back("box").is_some()); if core.way_back("box").is_some() { rt.block_on(core.undo_way_back("box")); } }
                "keep" => rt.block_on(core.keep_way_back("box", false)),
                "more" => { rt.block_on(core.extend_way_back("box")); std::thread::sleep(Duration::from_secs(17)); println!("after the first deadline: left {:?}, on the server {}", core.way_back("box").map(|v| v.left.as_secs()), root("cat /run/brossh-way-back-*/left /run/brossh-way-back-*/state").replace('\n', " ")); rt.block_on(core.undo_way_back("box")); }
                _ => {} } }
            if start.elapsed() > Duration::from_secs(100) { println!("GAVE UP"); break; }
            std::thread::sleep(Duration::from_millis(200));
        }
        if *act == "keep" { println!("kept at {:.1}s; waiting for the old deadline", start.elapsed().as_secs_f32()); std::thread::sleep(Duration::from_secs(16)); }
        core.close_way_back("box");
        rt.block_on(core.close_session(live.id)).ok();
        let after = root(STATE);
        if before == after { println!("SAME AS BEFORE") } else { println!("DIFFERENT");
            for l in before.lines().filter(|l| !after.contains(l)) { println!("  - {l}"); } for l in after.lines().filter(|l| !before.contains(l)) { println!("  + {l}"); } }
    }
    println!("\n{}", root("ls -la /root | grep brossh; find /root/brossh-undone* -type f | xargs ls -la; systemctl --failed --no-legend; journalctl -q --no-pager -t sudo | cut -c1-330 | tail -4; journalctl -q --no-pager -u 'brossh-way-back-*' | tail -25; ls -la /run | grep brossh"));
    core.lock_vault();
    let _ = std::fs::remove_dir_all(dir);
}
