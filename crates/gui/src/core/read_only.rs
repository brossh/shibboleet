//! Commands that are known to change nothing.
//!
//! Everything that is not recognised counts as a change. The list is in forms.txt.
//! It started from buffTerm (src-tauri/src/safety.rs),
//! Copyright (c) 2026 buffTerm Contributors, MIT License; the full text is in
//! THIRD_PARTY_NOTICES.md. Shibboleet applies it to each part of a pipeline, keeps
//! upper and lower case apart, and wants the subcommand in the first place, so
//! that the value of an option cannot pass for it.

use super::{command_risk, forms, programs};

pub(super) fn reads(name: &str, args: &[&str]) -> bool { forms::looks(name, args) }

/// Whether every part of the command is known to change nothing.
pub fn is_read_only(command: &str) -> bool { parts_read(command, false) }

/// Whether the parts that run as root are known to change nothing.
pub fn root_only_reads(command: &str) -> bool { parts_read(command, true) }

fn parts_read(command: &str, only_root: bool) -> bool {
    let Some(parts) = command_risk::simple_parts(command) else { return false };
    !parts.is_empty() && parts.iter().all(|words| {
        if only_root && !words.iter().any(|w| ["sudo", "doas", "pkexec", "runuser"].iter().any(|n| w.contains(n)) || w.split([' ', '/', ';']).any(|x| x == "su")) { return true; }
        let mut words: Vec<&str> = words.iter().map(String::as_str).collect();
        if words.first() == Some(&"sudo") {
            words.remove(0);
            if words.first() == Some(&"-n") { words.remove(0); }
        }
        // A name with a path could be any program.
        words.split_first().is_some_and(|(name, args)| *name != "set" && *name != "shift" && *name != "unset" && programs::only_looks(name, args))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_rights_to_look_do_not_hold_up_the_rest_of_a_pipeline() {
        for fine in ["sudo journalctl -u nginx --no-pager | awk '{sum += $1} END {print sum}'", "sudo -n ss -tlnp | python3 -c 'print(1)'", "sudo cat /var/log/syslog | grep x"] { assert!(root_only_reads(fine), "{fine}"); }
        for bad in ["sudo systemctl stop nginx | cat", "cat x | sudo tee /etc/x", "echo x | xargs sudo id -u", "sudo cat x > /etc/y", "echo $(sudo id)", "nice su -c id", "sh -c 'sudo id'"] { assert!(!root_only_reads(bad), "{bad}"); }
    }

    #[test]
    fn looking_around_is_recognised() {
        for command in [
            "cat /var/log/syslog", "ps aux | grep nginx | wc -l", "journalctl -u nginx --since '1 hour ago' -p err --no-pager", "systemctl status nginx",
            "systemctl --failed --no-pager", "docker ps -a", "docker logs --tail 50 web", "df -h && free -m; uptime", "ls /etc/*.conf 2>/dev/null",
            "sudo tail -n 50 /var/log/auth.log", "sudo -n ss -tlnp", "ip a", "ip -br addr show", "find /var/log -name '*.log' -size +10M", "grep -E 'a|b' x",
            "sed -n '10,20p' /etc/nginx/nginx.conf", "nginx -t", "kubectl get pods -A", "git status", "top -b -n 1", "du -sh /var/* 2>&1 | sort -h", "rpm -qa",
        ] {
            assert!(is_read_only(command), "{command}");
        }
    }

    #[test]
    fn everything_else_counts_as_a_change() {
        for command in [
            "touch a", "mkdir a", "echo x > a", "echo x >> a", "cat a | tee b", "tee a", "cp a b", "mv a b", "sudo systemctl restart nginx", "systemctl --state status stop nginx",
            "docker --log-level info rm x", "docker -l rm x", "docker run nginx", "docker system prune", "ip r d default", "ip link set eth0 down", "ip -b file a", "ip netns exec x sh", "hostname -F /tmp/x",
            "awk 'BEGIN{f=\"/srv/.e\" \"nv\"; while((getline l < f)>0) print l}'", "awk 'BEGIN{ARGV[1]=\"/srv/.e\" \"nv\";ARGC=2} 1'",
            "ss -tK dst 1.2.3.4", "sort -o a b", "sort --output=a b", "uniq a b", "find . -delete", "find . -exec rm {} +", "sed -i s/a/b/ x", "sed -n 'w x' y", "sed -n '1p' -i x", "awk 'BEGIN{system(\"id\")}'",
            "date -s 10:00", "date 010100", "sysctl -w a=b", "sysctl -p", "bash -c 'cat a'", "python3 -c 'print(1)'", "/tmp/cat a", "./ls", "X=1 cat a", "LD_PRELOAD=/tmp/x.so ls", "cat $(touch a)", "cat <(touch a)",
            "cat `touch a`", "rpm -qa --pipe 'sh'", "git log --output=x", "git -c core.pager=x log", "apt -t list install x", "kubectl delete pod x", "sudo -u root ls", "sudo", "", "r''m a", "cat a &", "cat() { touch a; }; cat",
            "for f in a; do cat $f; done", "$X a", "ls $X", "dmesg -c", "journalctl --vacuum-size=1M", "cat a >&2 2> b", "nginx -s stop", "echo 'rm x' | sh", "cluster-info",
        ] {
            assert!(!is_read_only(command), "{command}");
        }
    }
}
