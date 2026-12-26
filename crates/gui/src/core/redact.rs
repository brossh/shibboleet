//! Removes passwords, keys and tokens from text that is about to be written to disk.
//!
//! It errs on the side of removing too much. It cannot recognise a password that
//! looks like any other word and stands where nothing marks it as one.

use regex::{Captures, Regex};
use std::sync::LazyLock;

const GONE: &str = "***";
/// What an agent sees instead of a secret. It says that something is missing,
/// so that it is not written back into a file by mistake.
pub const HIDDEN: &str = "[hidden-by-Shibboleet]";

fn re(text: &str) -> Regex {
    Regex::new(text).expect("a constant pattern")
}

/// Names that announce a secret value.
const NAMES: &str = r"pass(?:word|wd|phrase|code)?|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|encryption[_-]?key|auth[_-]?key|account[_-]?key|credentials?|otp|pin";
/// One value: quoted, or up to the next blank or separator.
const VALUE: &str = r#"(?:\$?"(?:[^"\\]|\\.)*"|\$?'[^']*'|[^\s;&|,)"']+)"#;

static KEY_BLOCK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)-----BEGIN [A-Z0-9 ]*(?:PRIVATE KEY|SECRET)[A-Z ]*-----.*?(?:-----END [A-Z0-9 ]*-----|\z)"));
static PPK: LazyLock<Regex> = LazyLock::new(|| re(r"(?s)PuTTY-User-Key-File-\d.*?(?:Private-MAC:\s*\S+|\z)"));
static URL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b([a-z][a-z0-9+.-]*://[^\s:/@]*):[^\s/@]+(?:@[^\s/@]+)*@"));
static HEADER: LazyLock<Regex> = LazyLock::new(|| re(r#"(?i)\b((?:proxy-)?authorization\s*[:=]\s*|cookie\s*:\s*|x-[a-z-]*(?:key|token)\s*:\s*)[^"'\r\n]+"#));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9+/_.=~-]{6,}"));
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| re(&format!(r#"(?i)([\w.-]*(?:{NAMES})[\w-]*["']?\s*(?:=>|:=|[=:])\s*){VALUE}"#)));
static OPTION: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?i)(\s--?[\w-]*(?:{NAMES})[\w-]*\s+){VALUE}")));
static SQL: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(?i)(\b(?:identified\s+(?:with\s+\S+\s+)?(?:by|as)|(?:encrypted\s+)?password(?:\s+to)?|requirepass|masterauth)\s+){VALUE}")));
/// The same in output and logs, where the word password is often followed by ordinary words.
static SQL_QUOTED: LazyLock<Regex> = LazyLock::new(|| re(&format!(
    r#"(?i)(\b(?:identified\s+(?:with\s+\S+\s+)?(?:by|as)|requirepass|masterauth)\s+){VALUE}|(\b(?:encrypted\s+)?password(?:\s+to)?\s+)(?:"[^"\n]+"|'[^'\n]+')"#
)));
/// Programs that take a password glued to the option: `mysql -pSECRET`.
static GLUED: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(\b(?:mysql[\w-]*|mariadb[\w-]*|7za?|7zr|rar|unrar|sshpass|mongo\w*|plink|pscp|psftp)\b[^|;&\n]*?\s-p){VALUE}")));
/// Programs that take it as the next word.
static NEXT: LazyLock<Regex> = LazyLock::new(|| re(&format!(
    r"(\b(?:(?:sshpass|mongo\w*|(?:docker|podman|helm\s+registry|oc|az|buildah|skopeo)\s+login|useradd|usermod|rabbitmqadmin|cqlsh)\b[^|;&\n]*?\s-p|(?:un)?zip\b[^|;&\n]*?\s-P|redis-cli\b[^|;&\n]*?\s-a|ldap\w+\b[^|;&\n]*?\s-w|(?:plink|pscp|psftp)\b[^|;&\n]*?\s-pw|ipmitool\b[^|;&\n]*?\s-P|sqlcmd\b[^|;&\n]*?\s-P|openssl\s+passwd(?:\s+-\w+)*|snmp\w+\b[^|;&\n]*?\s-[cAX])\s+){VALUE}"
)));
static USER_PAIR: LazyLock<Regex> = LazyLock::new(|| re(r#"(\b(?:curl|http|https|wget)\b[^|;&\n]*?\s(?:-u|--user|--proxy-user|-U|-a)[\s=]+["']?[^\s:"']+:)[^\s"']+"#));
static SAMBA: LazyLock<Regex> = LazyLock::new(|| re(r#"(\s(?:-U|--user)[\s=]*["']?[^\s%"']+%)[^\s"']+"#));
static OPENSSL: LazyLock<Regex> = LazyLock::new(|| re(r"\b(pass:)[^\s;&|]+"));
static HTPASSWD: LazyLock<Regex> = LazyLock::new(|| re(r"(\bhtpasswd\s+-\w*b\w*(?:\s+-\w+)*\s+\S+\s+\S+\s+)[^\s;&|]+"));
/// `echo SECRET | passwd --stdin` and its relatives.
static PIPED: LazyLock<Regex> = LazyLock::new(|| re(
    r"\b(echo|printf)\s+[^|\n]*(\|\s*(?:sudo\s+(?:-\S+\s+)*)?(?:chpasswd|passwd|cryptsetup|gpg|su|smbpasswd|htpasswd|kinit|sudo\s+(?:-\S+\s+)*-\w*S|\S+[^|\n]*--?(?:password|passphrase|pass|token)[\w-]*stdin))"
));
static SUDO_STDIN: LazyLock<Regex> = LazyLock::new(|| re(r"\b(echo|printf)\s+[^|\n]*(\|\s*sudo\s+(?:-\S+\s+)*-\w*S)"));
static HERE_STRING: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"(<<<\s*){VALUE}")));
static KNOWN: LazyLock<Regex> = LazyLock::new(|| re(
    r"\b(?:(?:AKIA|ASIA)[0-9A-Z]{16}|gh[pousr]_\w{16,}|github_pat_\w+|glpat-[\w-]+|xox[abeprs]-[\w-]+|sk-[\w-]{16,}|sk_(?:live|test)_\w+|eyJ[\w-]+\.[\w-]+(?:\.[\w-]*)?|AIza[\w-]{20,}|AGE-SECRET-KEY-\w+|hv[sb]\.[\w-]+|npm_\w{20,}|dop_v1_\w+)"
));
/// Password hashes as in /etc/shadow.
static CRYPT: LazyLock<Regex> = LazyLock::new(|| re(r"\$(?:1|2[abxy]?|5|6|7|y|gy|argon2\w*|apr1|scrypt|pbkdf2[\w-]*)\$[^\s:'\x22]{8,}"));
static LONG: LazyLock<Regex> = LazyLock::new(|| re(r"[A-Za-z0-9+_=-]{16,}"));

fn looks_random(word: &str) -> bool {
    let has = |test: fn(&u8) -> bool| word.as_bytes().iter().any(test);
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    let hex = word.len() >= 32 && digits > 0 && word.bytes().all(|b| b.is_ascii_hexdigit());
    let base32 = digits > 0 && word.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7'));
    let mixed = word.len() >= 20 && digits > 1 && has(u8::is_ascii_uppercase) && has(u8::is_ascii_lowercase)
        // Names made of words, such as kube-Proxy-config-2024, keep their separators.
        && !word.split(['-', '_']).all(|part| part.len() < 12);
    hex || base32 || mixed
}

/// Text without anything that looks like a secret.
pub fn text(text: &str) -> String {
    clean(text, GONE, false)
}

/// Output, terminal text and files on their way to an agent. Checksums, commit
/// numbers and settings such as `password = yes` stay, because work depends on them.
pub fn for_agent(text: &str) -> String {
    clean(text, HIDDEN, true)
}

/// Values that say something about a secret without being one.
fn tells_nothing(value: &str) -> bool {
    let bare = value.trim_matches(['"', '\'', '$']);
    bare.is_empty() || matches!(bare.to_ascii_lowercase().as_str(),
        "yes" | "no" | "true" | "false" | "on" | "off" | "none" | "null" | "nil" | "undefined" | "required" | "optional" | "prohibit-password" | "string" | "str" | "&str" | "bool" | "int" | "number" | "bytes" | "x" | "*" | "!" | "!!")
        || value.starts_with("${") || value.starts_with("$(") || value.starts_with("{{") || value.starts_with("<")
        || value.starts_with('$') && bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || bare.contains(HIDDEN)
}

fn clean(text: &str, gone: &str, for_agent: bool) -> String {
    let keep = |pattern: &Regex, text: String| pattern.replace_all(&text, |c: &Captures| {
        let before = c.iter().skip(1).flatten().next().map_or("", |m| m.as_str());
        let value = &c[0][before.len()..];
        if for_agent && tells_nothing(value) { c[0].to_owned() } else { format!("{before}{gone}") }
    }).into_owned();
    // Agents work with line numbers, so the lines of a removed key stay.
    let key = |c: &Captures| format!("[private key removed]{}", "\n".repeat(if for_agent { c[0].matches('\n').count() } else { 0 }));
    let mut out = KEY_BLOCK.replace_all(text, key).into_owned();
    out = PPK.replace_all(&out, key).into_owned();
    out = CRYPT.replace_all(&out, gone).into_owned();
    out = URL.replace_all(&out, |c: &Captures| format!("{}:{gone}@", &c[1])).into_owned();
    for pattern in [&*PIPED, &*SUDO_STDIN] {
        out = pattern.replace_all(&out, |c: &Captures| format!("{} {gone} {}", &c[1], &c[2])).into_owned();
    }
    for pattern in [&*HEADER, &*USER_PAIR, &*SAMBA, &*OPENSSL, &*HTPASSWD, &*GLUED, &*NEXT, &*OPTION, &*ASSIGNED, if for_agent { &*SQL_QUOTED } else { &*SQL }, &*HERE_STRING] {
        out = keep(pattern, out);
    }
    out = SCHEME.replace_all(&out, |c: &Captures| format!("{} {gone}", &c[1])).into_owned();
    out = KNOWN.replace_all(&out, gone).into_owned();
    if for_agent {
        return out;
    }
    LONG.replace_all(&out, |c: &Captures| if looks_random(&c[0]) { gone.to_owned() } else { c[0].to_owned() }).into_owned()
}

static HERE_DOC: LazyLock<Regex> = LazyLock::new(|| re(r#"<<-?\s*\\?["']?([A-Za-z_][\w.-]*)["']?"#));

/// A command without secrets and without the texts it carries in here-documents.
pub fn command(command: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut lines = command.lines();
    while let Some(line) = lines.next() {
        out.push(line.to_owned());
        for end in HERE_DOC.captures_iter(line).map(|c| c[1].to_owned()) {
            let mut skipped = 0;
            let mut closed = false;
            for body in lines.by_ref() {
                if body.trim() == end { closed = true; break; }
                skipped += 1;
            }
            out.push(format!("[{skipped} lines of text not saved]"));
            if closed { out.push(end); }
        }
    }
    text(&out.join("\n"))
}

static PRIVATE_SOURCE: LazyLock<Regex> = LazyLock::new(|| re(
    r"(?i)shadow|\.env\b|\benv\b|printenv|\bset\b\s*$|id_(?:rsa|dsa|ecdsa|ed25519)|\.(?:pem|key|ppk|p12|pfx|kdbx?|jks|keytab)\b|credential|\.pgpass|\.my\.cnf|\.netrc|kubeconfig|\.kube|secret|passw|token|history|/proc/\S*/environ|\bgpg\b|\bpass\b|vault"
));

/// The output of this command may consist of secrets, so nothing of it is kept.
pub fn shows_secrets(command: &str) -> bool {
    PRIVATE_SOURCE.is_match(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_in_commands_are_removed() {
        for line in [
            "mysql -u root -pHunter2x shop -e 'select 1'", "mysqldump --password=Hunter2x shop", "mysql --password Hunter2x",
            "PGPASSWORD=Hunter2x psql -h db", "export DB_PASSWORD='Hunter2x and more'", "sshpass -p Hunter2x ssh a@b", "sshpass -pHunter2x ssh a@b",
            "curl -u admin:Hunter2x https://x", "curl https://admin:Hunter2x@x/y", "curl -H 'Authorization: Bearer Hunter2x' https://x",
            "curl -H \"X-Api-Key: Hunter2x\" https://x", "echo Hunter2x | passwd --stdin bob", "echo 'bob:Hunter2x' | sudo chpasswd",
            "echo Hunter2x | sudo -S systemctl restart nginx", "echo Hunter2x | docker login -u me --password-stdin",
            "docker login -u me -p Hunter2x", "redis-cli -a Hunter2x ping", "zip -P Hunter2x a.zip b", "7z a -pHunter2x a.7z b",
            "smbclient //h/s -U bob%Hunter2x", "ldapsearch -D cn=a -w Hunter2x", "openssl enc -aes-256-cbc -pass pass:Hunter2x",
            "htpasswd -b /etc/x bob Hunter2x", "psql -c \"ALTER USER bob PASSWORD 'Hunter2x'\"", "mysql -e \"CREATE USER a IDENTIFIED BY 'Hunter2x'\"",
            "kubectl create secret generic x --from-literal=password=Hunter2x", "echo '{\"password\": \"Hunter2x\"}' > /tmp/x",
            "redis-cli config set requirepass Hunter2x", "passwd --stdin bob <<< Hunter2x", "TOKEN=\"$Hunter2x\" ./run", "mongo -u a -p Hunter2x",
            "cat > /etc/app.conf <<EOF\nuser=bob\nkey Hunter2x\nEOF\nsystemctl restart app", "cat <<'E' >x\nHunter2x",
        ] {
            let saved = command(line);
            assert!(!saved.contains("Hunter2x"), "{line}\n -> {saved}");
        }
    }

    #[test]
    fn keys_and_tokens_are_removed_from_any_text() {
        let key = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----";
        for (secret, line) in [
            ("b3Blbn", format!("cat x\n{key}\nend")), ("b3Blbn", key[..60].to_owned()),
            ("AKIAIOSFODNN7EXAMPLE", "id AKIAIOSFODNN7EXAMPLE".into()), ("ghp_", "use ghp_0123456789abcdefABCDEF0123456789abcd".into()),
            ("eyJhbGci", "t eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln".into()), ("9f86d081", "k 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".into()),
            ("JBSWY3DPEHPK3PXP", "totp JBSWY3DPEHPK3PXP".into()), ("wJalrXUt", "s wJalrXUtnFEMIK7MDENG1bPxRfiCYEXAMPLEKEY".into()),
        ] {
            let saved = text(&line);
            assert!(!saved.contains(secret), "{line}\n -> {saved}");
        }
    }

    #[test]
    fn agents_see_output_without_secrets() {
        for (line, secret) in [
            ("DB_PASSWORD=Hunter2x", "Hunter2x"), ("password = \"Hunter 2x\"", "Hunter"), ("  api_key: Hunter2x", "Hunter2x"), ("url = postgres://app:Hunter2x@db/shop", "Hunter2x"),
            ("root:$6$abcdefgh$0123456789abcdefghij:19000:0:99999:7:::", "0123456789"), ("Authorization: Bearer abcdefgh12345", "abcdefgh"), ("{\"token\": \"Hunter2x\"}", "Hunter2x"),
            ("AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMIK7MDENG", "wJalr"), ("x ghp_0123456789abcdefABCDEF0123456789abcd", "ghp_"), ("requirepass Hunter2x", "Hunter2x"),
        ] {
            let shown = for_agent(line);
            assert!(!shown.contains(secret) && shown.contains(HIDDEN), "{line} -> {shown}");
            assert_eq!(for_agent(&shown), shown, "cleaning twice changes nothing");
        }
    }

    #[test]
    fn agents_keep_what_their_work_depends_on() {
        for line in [
            "PasswordAuthentication yes", "PermitRootLogin prohibit-password", "password: String", "token = ${TOKEN}", "password = $DB_PASS", "auth_token: true", "passwd:x", "root:x:0:0:root:/root:/bin/bash",
            "commit 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b", "SHA256:nThbg6kXUpJWGl7E1IGOCspRomTxdCARLviKw6E5SY8", "sha256 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
            "Dec 23 10:00:01 web sshd[812]: Accepted publickey for root", "container 3f4e5d6c7b8a", "Failed password for root from 10.0.0.1 port 22 ssh2", "passwords are checked by PAM",
        ] {
            assert_eq!(for_agent(line), line);
        }
    }

    #[test]
    fn ordinary_commands_stay_readable() {
        for line in [
            "systemctl restart nginx", "apt-get install -y postgresql-client-16", "tar -czf /srv/backup/site-2026-12-23.tar.gz /var/www/html",
            "journalctl -u nginx --since '1 hour ago' -p err", "docker run -p 8080:80 -d nginx:1.27", "mkdir -p /srv/www/releases/20261223",
            "cp -p a b", "ssh -p 2222 deploy@10.20.0.11", "kubectl -n kube-system rollout restart deployment/coredns", "chmod 640 /etc/nginx/nginx.conf",
            "Edit /etc/nginx/nginx.conf (+1 -1 lines)", "find / -name '*.log' -size +100M", "grep -n PasswordAuthentication /etc/ssh/sshd_config",
        ] {
            assert_eq!(command(line), line);
        }
    }

    #[test]
    fn the_rest_of_a_here_document_command_is_kept() {
        assert_eq!(command("cat > a <<EOF\none\ntwo\nEOF\nls -l a"), "cat > a <<EOF\n[2 lines of text not saved]\nEOF\nls -l a");
    }
}
