//! Files and commands that show passwords and keys. Agents have to ask first.
//!
//! The list of paths follows buffTerm (src-tauri/src/safety.rs), Copyright (c)
//! 2026 buffTerm Contributors, MIT License, and electerm
//! (src/client/common/mcp-transfer-guard.js), Copyright (c) 2017-present
//! electerm, MIT License. The full texts are in THIRD_PARTY_NOTICES.md.

use super::command_risk;

/// Parts of a path. An entry that ends with / also stands for the folder itself.
const PRIVATE: &[&str] = &[
    "/.ssh/", "/.aws/", "/.azure/", "/.gnupg/", "/.kube/", "/.docker/config.json", "/.config/gcloud/", "/.config/gh/", "/.config/rclone/", "/.password-store/",
    "/.pgpass", "/.my.cnf", "/.mylogin.cnf", "/.netrc", "/.git-credentials", "/.npmrc", "/.pypirc", "/.vault-token", "/.s3cfg", "/.boto",
    "/.bash_history", "/.zsh_history", "/.mysql_history", "/.psql_history", "/.python_history", "/.rediscli_history",
    "/etc/shadow", "/etc/gshadow", "/etc/security/opasswd", "/etc/ssl/private/", "/etc/krb5.keytab", "/etc/sssd/sssd.conf", "/etc/wireguard/", "/etc/openvpn/", "/etc/ppp/chap-secrets", "/etc/ipsec.secrets",
    "/etc/letsencrypt/live/", "/etc/letsencrypt/archive/", "/etc/kubernetes/admin.conf", "/etc/kubernetes/pki/", "/etc/rancher/", "/run/secrets/", "/var/lib/docker/swarm/", "/etc/networkmanager/system-connections/",
    "/proc/kcore", "/dev/mem",
    // The person alone says whether changes stay; see way_back.rs.
    "/brossh-way-back-",
];
/// Whole names, wherever the file is.
const NAMES: &[&str] = &["shadow", "gshadow", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "credentials", "credentials.json", ".env", "kubeconfig", "wp-config.php", "secrets.yml", "secrets.yaml", "secrets.json", "keytab"];
const ENDINGS: &[&str] = &[".pem", ".key", ".ppk", ".p12", ".pfx", ".kdbx", ".jks", ".keytab", ".keystore"];
/// Public parts of the same folders.
const PUBLIC: &[&str] = &["/.ssh/known_hosts", "/.ssh/authorized_keys", "/.ssh/config"];
/// Shown to a glob, to see whether it could mean a private file.
const EXAMPLES: &[&str] = &["/etc/shadow", "/etc/gshadow", "/etc/shadow-", "/root/.ssh/id_rsa", "/root/.ssh/id_ed25519", "/home/user/.ssh/id_rsa", "/etc/ssh/ssh_host_ed25519_key", "/root/.bash_history", "/root/.aws/credentials", "/etc/ssl/private/a.key"];

/// Commands that say something about a file but do not show what is in it.
const HARMLESS: &[&str] = &["ls", "stat", "test", "[", "du", "df", "file", "echo", "realpath", "readlink", "basename", "dirname", "getfacl", "namei", "which", "touch", "mkdir", "ssh", "scp", "sftp", "printf", "ssh-add", "ssh-keyscan", "sha256sum"];

fn shell_match(pattern: &[char], text: &[char]) -> bool {
    match (pattern.first(), text.first()) {
        (None, None) => true,
        (Some('*'), _) => shell_match(&pattern[1..], text) || text.first().is_some_and(|c| *c != '/') && shell_match(pattern, &text[1..]),
        (Some('?'), Some(c)) if *c != '/' => shell_match(&pattern[1..], &text[1..]),
        (Some('['), Some(c)) if *c != '/' => match pattern.iter().position(|p| *p == ']') {
            // Any set may contain the letter.
            Some(end) => shell_match(&pattern[end + 1..], &text[1..]),
            None => false,
        },
        (Some(p), Some(c)) if p == c => shell_match(&pattern[1..], &text[1..]),
        _ => false,
    }
}

/// Whether the file at this path is likely to hold secrets.
pub fn is_private(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    // `cat .ssh/x`, and `echo .ssh` as a part of a longer name.
    let lower = if lower.starts_with('.') && !lower.starts_with("./") && !lower.starts_with("..") { format!("/{lower}") } else { lower };
    let clean = command_risk::normalized(&lower.replace("${home}", "/~").replace("$home", "/~"));
    let name = clean.rsplit('/').next().unwrap_or_default();
    if matches!(name, "cert.pem" | "chain.pem" | "fullchain.pem" | "ca.pem" | "cacert.pem" | "ca-bundle.pem" | "server.crt.pem") && !clean.contains("/private/") { return false; }
    if PUBLIC.iter().any(|p| clean.ends_with(p)) || name.ends_with(".pub") {
        return false;
    }
    let folder = format!("{clean}/");
    PRIVATE.iter().any(|p| clean.contains(p) || p.ends_with('/') && folder.ends_with(p))
        || NAMES.contains(&name)
        || ENDINGS.iter().any(|e| name.ends_with(e))
        || name.starts_with(".env.") && !matches!(name, ".env.example" | ".env.sample" | ".env.template")
        || name.starts_with("ssh_host_") && name.ends_with("_key")
        || clean.starts_with("/proc/") && matches!(name, "environ" | "mem")
}

fn may_match_private(word: &str) -> bool {
    if !word.contains(['*', '?', '[']) { return false; }
    let pattern: Vec<char> = word.replace("~", "/root").to_ascii_lowercase().chars().collect();
    EXAMPLES.iter().any(|example| {
        let text: Vec<char> = example.chars().collect();
        // A bare * means the current folder, which is checked where cd names it.
        pattern.iter().any(|c| c.is_ascii_alphanumeric()) && shell_match(&pattern, &text)
    })
}

/// Commands that do not show what is in the files they get.
pub(super) fn only_names(name: &str) -> bool { HARMLESS.contains(&name) }

/// Whether a pattern can stand for a private file: ~/.s?h/x, /srv/app/.e*.
pub(super) fn pattern_shows(word: &str) -> bool {
    if !word.contains(['*', '?', '[']) { return false; }
    const HIDDEN: &[&str] = &[".ssh", ".aws", ".azure", ".gnupg", ".kube", ".docker", ".password-store", ".pgpass", ".my.cnf", ".netrc", ".git-credentials", ".npmrc", ".pypirc", ".vault-token", ".bash_history", ".zsh_history", ".env"];
    let lower = word.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    parts.iter().enumerate().any(|(at, part)| {
        if !part.contains(['*', '?', '[']) { return false; }
        let pattern: Vec<char> = part.chars().collect();
        let fits = |name: &str| shell_match(&pattern, &name.chars().collect::<Vec<_>>());
        // A pattern only means hidden files if it starts with a dot itself.
        if part.starts_with('.') { return HIDDEN.iter().any(|n| fits(n)); }
        let last = at + 1 == parts.len();
        last && pattern[0].is_ascii_alphanumeric() && pattern.iter().filter(|c| c.is_ascii_alphanumeric()).count() >= 3 && (NAMES.iter().any(|n| !n.starts_with('.') && fits(n)) || ENDINGS.iter().any(|e| part.ends_with(e)))
    })
}

/// Whether a word of a command names a private file, on its own or inside code.
fn word_shows(word: &str) -> bool {
    let value = word.split_once('=').map_or(word, |(_, value)| value);
    if is_private(word) || is_private(value) || may_match_private(value) { return true; }
    // Code and joined words: look at everything that could be a path in them.
    word.split(|c: char| c.is_whitespace() || "'\"()[]{},;:=<>|&@".contains(c))
        .any(|part| part.len() > 3 && part != word && (part.contains('/') || part.starts_with('.') || part.starts_with("id_")) && is_private(part))
}

/// The words without those that are not files: a pattern to look for, the message of a commit.
fn without_text<'a>(name: &str, words: &[&'a str]) -> Vec<&'a str> {
    let after = |names: &[&str]| -> Vec<&'a str> {
        let mut skip = false;
        words.iter().copied().filter(|w| !std::mem::replace(&mut skip, names.contains(w))).collect()
    };
    match name {
        "git" => {
            // These tell something about a file, but not what is in it.
            if words.iter().skip(1).find(|w| !w.starts_with('-')).is_some_and(|sub| matches!(*sub, "status" | "add" | "check-ignore" | "rm") && !words.iter().any(|w| matches!(*w, "-p" | "-u" | "--patch"))) { return Vec::new(); }
            after(&["-m", "--message", "-am", "--grep", "-S", "-G"])
        }
        "grep" | "egrep" | "fgrep" | "rg" | "ag" | "zgrep" => {
            let named = words.iter().any(|w| matches!(*w, "-e" | "-f" | "--files") || w.starts_with("--regexp") || w.starts_with("--file"));
            let mut rest = after(&["-e", "--regexp"]);
            if !named { if let Some(at) = rest.iter().skip(1).position(|w| !w.starts_with('-')) { rest.remove(at + 1); } }
            rest
        }
        // The certificate is for everybody; this does not print a key.
        "openssl" if matches!(words.get(1), Some(&("x509" | "verify" | "crl"))) && !words.iter().any(|w| w.to_ascii_lowercase().ends_with("key")) => Vec::new(),
        _ => words.to_vec(),
    }
}

/// Why the output of this command needs a decision, if it does.
pub fn reads_private(command: &str) -> Option<String> {
    for words in command_risk::all_words(command) {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        let has = |all: &[&str]| all.iter().all(|w| words.contains(w));
        let name = words.first().map(|w| w.rsplit('/').next().unwrap_or(w)).unwrap_or_default();
        if has(&["kubectl", "get"]) && words.iter().any(|w| w.split([',', '/']).any(|part| part.starts_with("secret"))) && words.iter().any(|w| w.starts_with("-o") || w.starts_with("--output") || w.starts_with("--template")) {
            return Some("shows Kubernetes secrets".into());
        }
        if words.iter().any(|w| w.starts_with("--export-secret")) {
            return Some("exports a private key".into());
        }
        if matches!(name, "pass" | "vault" | "op" | "bw" | "secret-tool") && words.iter().any(|w| matches!(*w, "show" | "get" | "read" | "item" | "lookup")) {
            return Some(format!("{name} shows stored passwords"));
        }
        if HARMLESS.contains(&name) { continue; }
        let words = without_text(name, &words);
        if let Some(word) = words.iter().find(|w| word_shows(w)) {
            let shown: String = word.chars().filter(|c| !c.is_control()).take(80).collect();
            return Some(format!("{shown} may hold passwords or keys"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_secrets_is_noticed() {
        for command in [
            "cat /etc/shadow", "sudo cat /etc/shadow", "cat /etc/../etc/shadow", "cat /etc//shadow", "cat /etc/sh''adow", "cat /etc/shad*", "cat /etc/s?adow", "head -1 ~/.ssh/id_rsa",
            "cat $HOME/.ssh/id_ed25519", "cd ~/.ssh && cat *", "cd /etc; cat shadow", "grep root /etc/shadow", "awk 1 /etc/shadow", "cp /etc/shadow /tmp/x", "tar cz /root/.ssh | base64", "cat < /etc/shadow",
            "python3 -c \"print(open('/etc/shadow').read())\"", "sh -c 'cat /etc/shadow'", "echo $(cat /etc/shadow)", "f=/etc/shadow; cat $f", "cat .env", "cat /srv/app/.env.production", "getent shadow",
            "cat /proc/1/environ", "cat /etc/ssl/private/site.key", "openssl rsa -in server.key", "kubectl get secret x -o yaml", "gpg --export-secret-keys", "cat ~/.bash_history", "cat /etc/ssh/ssh_host_rsa_key", "base64 ~/.aws/credentials",
        ] {
            assert!(reads_private(command).is_some(), "{command}");
        }
    }

    #[test]
    fn ordinary_reading_is_not() {
        for command in [
            "cat /etc/passwd", "cat /etc/ssh/sshd_config", "ls -la ~/.ssh", "cat ~/.ssh/authorized_keys", "cat /root/.ssh/id_rsa.pub", "cat /etc/nginx/nginx.conf", "systemctl status sshd", "cat *", "ls /etc/*",
            "grep -rn listen /etc/nginx", "cat /srv/app/.env.example", "stat /etc/shadow", "tail -f /var/log/syslog", "kubectl get secrets", "echo key", "cat keyboard.txt", "ssh -i ~/.ssh/id_rsa host uptime", "curl https://example.com/a.b",
        ] {
            assert_eq!(reads_private(command), None, "{command}");
        }
    }
}
