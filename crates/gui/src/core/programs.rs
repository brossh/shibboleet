//! What the programs do that an agent may start: which files they write, and
//! which of their options could start something else or send data away.

use super::command_risk::{
    analyze_again, awk_outline, awk_programs, basename, is_assignment, is_login_file, is_system_path, sed_scripts, sed_writes, sql_texts, under, Segment, INTERPRETERS, SHELLS, SQL_CLIENTS, SUBST,
};
use super::forms::{self, Parsed, Spec};
use super::loaded_code::{data_files, python_modules};
use super::ordinary::*;
use super::read_only::reads;

/// Whether the program certainly changes nothing, not even in the folders where the agent may work.
pub(super) fn only_looks(name: &str, a: &[&str]) -> bool {
    if reads(name, a) || name == "cd" { return true; }
    let Ok(p) = forms::options(name, a) else { return false };
    match name {
        "sed" | "gsed" => !p.has(&["f", "--file", "i", "--in-place"]) && sed_scripts(&p.plain()).iter().all(|s| sed_writes(s).is_empty()),
        "awk" | "gawk" | "mawk" | "nawk" | "original-awk" => p.words.first().is_some_and(|program| {
            let (code, targets) = awk_outline(awk_programs(&[(*program).to_owned()]).first().copied().unwrap_or_default());
            targets.is_empty() && awk_writes(&code) == 0 && !code.contains("system") && !code.contains('|') && super::hidden_code::awk_reads_unseen(program, &code).is_none()
        }),
        "tar" | "gtar" | "bsdtar" => p.has(&["t", "--list"]) && !p.has(&["x", "c", "--extract", "--create", "--get"]),
        "unzip" => p.has(&["l", "Z", "z", "t"]),
        "git" => {
            let Some((sub, rest)) = p.words.split_first().filter(|_| !p.has(&["c"])) else { return false };
            let own = |spec: &str| Spec::new(spec).parse(rest, false).ok().map(|(p, _)| p.words);
            match *sub {
                sub if GIT_LOOKS.contains(&sub) => own(GIT_SHOW).is_some(),
                "branch" => own("arv --all --remotes --verbose --show-current").is_some_and(|w| w.is_empty()) || rest.first() == Some(&"--list") && own("--list --all --remotes").is_some(),
                "tag" => rest.is_empty() || matches!(rest[0], "-l" | "--list") && own("ln? --list --sort:").is_some(),
                "remote" => matches!(rest, [] | ["-v" | "show" | "--verbose"] | ["show" | "get-url", _]),
                "stash" => matches!(rest, ["list" | "show"]),
                "reflog" => rest.is_empty(),
                "config" => matches!(rest, ["--list" | "-l" | "list"] | ["--get" | "get", _]),
                _ => false,
            }
        }
        _ => false,
    }
}

/// What the settings of a Git project could start, as far as it is not known to be harmless.
pub(super) fn git_settings_doubt(text: &str) -> Option<String> {
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) { continue; }
        if line.ends_with('\\') { return Some("a setting that goes on in the next line".into()); }
        let mut line = line;
        if let Some(rest) = line.strip_prefix('[') {
            let Some(end) = rest.rfind(']') else { return Some("a section Shibboleet cannot read".into()) };
            let (name, behind) = (&rest[..end], rest[end + 1..].trim());
            let (kind, sub) = name.split_once([' ', '.']).unwrap_or((name, ""));
            section = format!("{}\u{0}{}", kind.trim().to_ascii_lowercase(), sub.trim().trim_matches('"'));
            line = behind;
            if line.is_empty() || line.starts_with(['#', ';']) { continue; }
        }
        let (kind, sub) = section.split_once('\u{0}').unwrap_or_default();
        let (key, value) = line.split_once('=').map_or((line, "true"), |(k, v)| (k, v));
        let (key, value) = (key.trim().to_ascii_lowercase(), value.trim().trim_matches('"'));
        let key = key.as_str();
        let address = |v: &str| !v.contains("::") && !v.starts_with('-');
        let fine = match kind {
            "core" => matches!(key, "repositoryformatversion" | "filemode" | "logallrefupdates" | "ignorecase" | "precomposeunicode" | "symlinks" | "autocrlf" | "eol" | "safecrlf" | "quotepath" | "compression" | "untrackedcache" | "preloadindex" | "abbrev" | "sharedrepository" | "excludesfile" | "whitespace" | "sparsecheckout" | "sparsecheckoutcone" | "longpaths" | "commitgraph" | "multipackindex" | "bare" | "protectntfs" | "protecthfs" | "checkstat" | "trustctime")
                || matches!(key, "fsmonitor") && matches!(value, "false" | "0" | "") || key == "pager" && matches!(value, "cat" | "less" | ""),
            "remote" => matches!(key, "fetch" | "push" | "tagopt" | "prune" | "prunetags" | "mirror" | "promisor" | "partialclonefilter" | "gh-resolved" | "skipdefaultupdate") || matches!(key, "url" | "pushurl") && address(value),
            "branch" => key != "mergeoptions",
            "url" => matches!(key, "insteadof" | "pushinsteadof") && address(sub),
            "user" | "init" | "pull" | "push" | "fetch" | "color" | "column" | "advice" | "log" | "status" | "gc" | "index" | "feature" | "rerere" | "alias" | "commit" | "tag" | "receive" | "safe" | "blame" | "versionsort" | "gui" | "gitflow" | "help" | "format" | "rebase" | "stash" | "clone" | "checkout" | "maintenance" | "author" | "committer" => true,
            "pack" => key != "packsizelimit",
            "extensions" => matches!(key, "objectformat" | "partialclone" | "refstorage") || key == "worktreeconfig" && value == "false",
            "submodule" => key != "update" || !value.contains('!'),
            "lfs" => matches!(key, "repositoryformatversion" | "url" | "access" | "locksverify" | "fetchexclude" | "fetchinclude" | "pushurl"),
            "filter" => sub == "lfs" && (key == "required" || value.starts_with("git-lfs ") && value.chars().all(|c| c.is_ascii_alphanumeric() || "- %".contains(c))),
            "diff" => sub.is_empty() && matches!(key, "algorithm" | "renames" | "renamelimit" | "colormoved" | "colormovedws" | "mnemonicprefix" | "context" | "indentheuristic" | "submodule" | "noprefix"),
            "merge" => sub.is_empty() && matches!(key, "conflictstyle" | "ff" | "renamelimit" | "renames" | "log" | "stat"),
            "credential" => matches!(key, "helper") && matches!(value.split(' ').next(), Some("store" | "cache" | "osxkeychain" | "manager" | "libsecret" | "")) && !value.contains(['!', '/']) || matches!(key, "username" | "usehttppath"),
            "http" => matches!(key, "sslverify" | "postbuffer" | "extraheader" | "version" | "lowspeedlimit" | "lowspeedtime" | "maxrequestbuffer"),
            _ => false,
        };
        if !fine { return Some(format!("{kind}{}{sub}.{key}", if sub.is_empty() { "" } else { "." })); }
    }
    None
}

/// Options that only change what is shown. Left out: --output, --ext-diff, --textconv, --open-files-in-pager.
const GIT_SHOW: &str = "abcdefghiklmnopqrstuvwzBCDEFGHILMNPRSWX1 N S: G: L: U: m: n: --abbrev? --abbrev-commit --all --author: --after: --before: --since: --until: --grep: --oneline --graph --decorate? --no-decorate --stat? --numstat --shortstat --name-only --name-status --patch --no-patch --raw --summary --format? --pretty? --date: --max-count: --skip: --merges --no-merges --first-parent --reverse --follow --cached --staged --word-diff? --word-diff-regex: --color? --no-color --color-words? --unified: --minimal --patience --histogram --diff-algorithm: --ignore-space-change --ignore-all-space --ignore-blank-lines --ignore-space-at-eol --find-renames? --find-copies? --diff-filter: --full-index --binary --exit-code --quiet --no-ext-diff --no-textconv --no-index --no-prefix --relative? --text --topo-order --date-order --author-date-order --left-right --cherry-pick --cherry-mark --boundary --branches? --tags? --remotes? --glob: --exclude: --exclude-standard --others --deleted --modified --stage --unmerged --killed --ignored? --directory --no-empty-directory --error-unmatch --full-name --recurse-submodules? --short? --long --branch --porcelain? --untracked-files? --ignore-submodules? --column? --no-column --ahead-behind --show-stash --verify --symbolic --symbolic-full-name --abbrev-ref? --show-toplevel --show-prefix --show-cdup --git-dir --git-common-dir --is-inside-work-tree --is-bare-repository --absolute-git-dir --show-current --sq --default: --count --objects --use-bitmap-index --no-walk? --name-rev --always --dirty? --exact-match --contains? --match: --long --candidates: --heads --refs --symref --sort: --points-at: --merged? --no-merged? --line-porcelain --root --show-name --show-number --show-email --score-debug --incremental --ignore-rev: --ignore-revs-file: --batch? --batch-check? --check --compact-summary --cumulative --dirstat? --submodule? --cc --combined-all-paths --remerge-diff --show-signature --show-notes? --no-notes --source --use-mailmap --mailmap --log-size --full-diff --simplify-by-decoration --ancestry-path? --dense --sparse --full-history --no-renames --rename-empty --inter-hunk-context: --function-context --indent-heuristic --src-prefix: --dst-prefix: --ws-error-highlight: --pickaxe-all --pickaxe-regex --find-object: --skip-to: --rotate-to: --committer: --regexp-ignore-case --extended-regexp --fixed-strings --perl-regexp --basic-regexp --ignore-case --line-number --files-with-matches --files-without-match --name-only --null --only-matching --word-regexp --invert-match --untracked --no-exclude-standard --max-depth: --break --heading --show-function --context: --after-context: --before-context: --and --or --not --all-match --and --octopus --is-ancestor --fork-point --independent --connectivity-only --unreachable --no-dangling --strict --progress --no-progress --porcelain --verbose --stdout --numbered --no-numbered --size --human-readable --no-relative --list --bool --type: --head --hash? --dereference --no-optional-locks --ignore-other-worktrees";

const GIT_LOOKS: &[&str] = &["status", "log", "show", "diff", "shortlog", "describe", "rev-parse", "rev-list", "blame", "annotate", "ls-files", "ls-tree", "cat-file", "for-each-ref", "name-rev", "merge-base", "whatchanged", "cherry", "count-objects", "show-ref", "show-branch", "version", "check-ignore", "diff-tree", "diff-index", "diff-files", "range-diff", "grep"];

/// A mode with setuid and the like.
fn special_mode(p: &Parsed) -> bool { p.all(&["m", "--mode"]).iter().any(|m| m.contains(['s', 't', 'S', 'T']) || m.len() > 3 && !m.starts_with('0') && m.chars().all(|c| c.is_ascii_digit())) }

fn starts(a: &[&str], names: &[&str]) -> bool { a.iter().any(|x| names.iter().any(|n| x.starts_with(n))) }

impl Place {
    /// The options of the program, if Shibboleet knows all of them. The checks for dangerous
    /// commands see them again, one by one.
    fn take<'a>(&self, name: &str, a: &[&'a str], segment: &Segment) -> Result<Parsed<'a>, Doubt> {
        let parsed = forms::options(name, a).map_err(|option| Doubt::plain(if option.is_empty() { format!("Shibboleet does not know this use of {name}") } else { format!("Shibboleet does not know the option {} of {name}", short(&option)) }))?;
        match analyze_again(name, parsed.plain(), segment) { Some(why) => ask(why), None => Ok(parsed) }
    }

    pub(super) fn program(&self, name: &str, all: &[String], segment: &Segment, state: &mut State, depth: usize, fed: bool) -> Check {
        let args = strings(all);
        let a = args.as_slice();
        if fed {
            // Whatever arrives there can be an option.
            const SAFE_WITH_ANY: &[&str] = &["echo", "ls", "cat", "head", "tail", "wc", "stat", "file", "du", "grep", "egrep", "fgrep", "basename", "dirname", "readlink", "realpath", "md5sum", "sha1sum", "sha256sum", "sha512sum", "cut", "ps", "printf", "nm", "readelf"];
            let checks = matches!((name, a), ("php", ["-l"]) | ("gzip", ["-t"]) | ("shellcheck", []));
            return if SAFE_WITH_ANY.contains(&name) && (name == "printf" || reads(name, a)) || checks { Ok(()) } else { ask(format!("xargs gives {name} arguments nobody has seen")) };
        }
        const NETWORK: &[&str] = &["dig", "drill", "host", "nslookup", "ping", "ping6", "traceroute", "traceroute6", "tracepath", "mtr", "whois", "getent", "ssh-keyscan", "nc", "netcat", "scp", "rsync", "ssh"];
        if NETWORK.contains(&name) { self.sends(name, a, segment, state)?; }
        if matches!(name, "cd" | "pushd") {
            let to = positional(a, &[]);
            if a.iter().any(|x| x.starts_with('-') && !matches!(*x, "-" | "--" | "-P" | "-L")) { return ask(format!("Shibboleet does not know this use of {name}")); }
            let folder = match to.first() {
                None if name == "cd" => self.at_home("").map(|h| vec![h]),
                None | Some(&"-") => None,
                Some(to) => state.expand(to, self.home.as_deref()).and_then(|paths| paths.iter().map(|p| self.full(state, p)).collect::<Option<Vec<_>>>()).map(|p| p.concat()).filter(|p| !p.iter().any(|p| has_glob(p))),
            };
            state.go(folder, segment.sure || segment.after_ok && segment.after_sure(state));
            return Ok(());
        }
        if name == "popd" { state.cwd = None; state.fallback = None; return Ok(()); }
        if SHELLS.contains(&name) || interpreter(name).is_some() { return self.interpreted(name, a, segment, state, depth); }
        if SQL_CLIENTS.contains(&name) { return self.database(name, a, segment, state); }
        if matches!(name, "curl" | "wget" | "wget2") { return self.download(name, a, segment, state); }
        if let Some(done) = self.builtin(name, a, segment, state, depth) { return done; }
        if name == "sort" && reads(name, a) || name != "sort" && reads(name, a) {
            return match name {
                // They start programs with a key or with +!, and man reads its own settings.
                "less" | "more" | "man" | "info" | "bat" | "batcat" | "zless" | "zmore" if a.iter().any(|x| x.starts_with('+')) => ask(format!("{name} starts another program or writes a file")),
                "xmllint" if a.iter().any(|x| x.contains("://")) => ask("loads a file from another computer"),
                _ => Ok(()),
            };
        }
        let was_acted = std::mem::replace(&mut state.acted, true);
        match name {
            "date" | "hostname" => ask(format!("Shibboleet does not know this use of {name}; it could change the {}", if name == "date" { "clock" } else { "name of the server" })),
            "source" | "." => {
                state.acted = was_acted;
                let Some(file) = a.first() else { return Ok(()) };
                if matches!(*file, "~/.bashrc" | "~/.profile" | "~/.bash_profile" | "~/.zshrc" | "/etc/os-release" | "/etc/profile" | "/etc/bash_completion") { return Ok(()); }
                self.script(state, file, "source")
            }
            "mkdir" | "touch" | "mkfifo" => {
                let p = self.take(name, a, segment)?;
                if special_mode(&p) { return ask("gives a file more rights than usual"); }
                // An empty file can be a sign for a program, such as restart.txt.
                p.words.iter().try_for_each(|w| {
                    let own = state.expand(w, self.home.as_deref()).is_some_and(|all| all.iter().all(|v| self.full(state, v).is_some_and(|full| self.home.as_ref().is_some_and(|h| full.iter().all(|f| under(f, &[h.as_str()]))))));
                    self.target(state, w, if name == "touch" && !own { How::Change } else { How::Create })
                })
            }
            "mktemp" => {
                let p = self.take(name, a, segment)?;
                let folder = p.all(&["p", "--tmpdir"]).last().copied().unwrap_or(if p.has(&["t", "--tmpdir"]) { "/tmp" } else { "" });
                if p.words.is_empty() && !folder.is_empty() { self.target(state, &format!("{folder}/tmp.x"), How::Create)?; }
                p.words.iter().try_for_each(|w| self.target(state, &if folder.is_empty() || w.starts_with('/') { (*w).to_owned() } else { format!("{folder}/{w}") }, How::Create))
            }
            "tee" => self.take(name, a, segment)?.words.iter().try_for_each(|w| self.target(state, w, How::Change)),
            "rm" | "unlink" | "rmdir" => self.take(name, a, segment)?.words.iter().try_for_each(|w| self.target(state, w, How::Delete)),
            "cp" | "mv" | "install" | "ln" => { let p = self.take(name, a, segment)?; self.copy(name, &p, state) }
            "chmod" | "chown" | "chgrp" | "setfacl" | "chattr" => {
                let files = positional(a, &["--reference"]);
                let Some((mode, files)) = files.split_first() else { return Ok(()) };
                if name != "chmod" || a.iter().any(|x| x.starts_with('-') && !matches!(*x, "-R" | "-v" | "-c" | "-f" | "-x" | "-w")) || mode.contains('s') || mode.len() > 3 && !mode.starts_with('0') && mode.chars().all(|c| c.is_ascii_digit()) { return ask("changes who may use a file"); }
                let open = if mode.chars().all(|c| c.is_ascii_digit()) { mode.ends_with(['2', '3', '6', '7']) } else { mode.split(',').any(|m| m.contains('w') && !m.contains('-') && !m.starts_with(['u', 'g'])) };
                if open || mode.contains(['t', '$', 'X']) || a.contains(&"-R") { return ask("lets every user of the server change a file, or changes many files"); }
                files.iter().try_for_each(|p| self.target(state, p, How::Permissions))
            }
            "sed" | "gsed" => {
                let p = self.take(name, a, segment)?;
                if p.has(&["f", "--file"]) { return ask("runs a sed script nobody has seen"); }
                for script in sed_scripts(&p.plain()) {
                    self.frozen(&script, segment, state)?;
                    for file in sed_writes(&script) { self.target(state, &file, How::Change)?; }
                }
                if !p.has(&["i", "--in-place"]) { return Ok(()); }
                if p.all(&["i", "--in-place"]).iter().any(|suffix| suffix.contains(['/', '*'])) { return ask("writes the old files somewhere else"); }
                let from = usize::from(!p.has(&["e", "--expression"]));
                p.words.iter().skip(from).try_for_each(|w| self.target(state, w, How::Change))
            }
            "awk" | "gawk" | "mawk" | "nawk" | "original-awk" => {
                let p = self.take(name, a, segment)?;
                let Some(program) = p.words.first() else { return Ok(()) };
                self.frozen(program, segment, state)?;
                let (code, targets) = awk_outline(awk_programs(&[(*program).to_owned()]).first().copied().unwrap_or_default());
                for target in &targets { self.target(state, target, How::Change)?; }
                if awk_writes(&code) > targets.len() { return ask("the awk program writes a file whose name it computes"); }
                super::hidden_code::awk_reads_unseen(program, &code).map_or(Ok(()), ask)
            }
            "sort" | "shuf" => self.take(name, a, segment)?.all(&["o", "--output"]).into_iter().try_for_each(|w| self.target(state, w, How::Change)),
            "uniq" | "xxd" => self.take(name, a, segment)?.words.into_iter().skip(1).try_for_each(|w| self.target(state, w, How::Change)),
            "iconv" | "tree" => self.take(name, a, segment)?.all(&["o", "--output"]).into_iter().try_for_each(|w| self.target(state, w, How::Change)),
            "yq" => { let p = self.take(name, a, segment)?; if p.has(&["i", "--inplace"]) { p.words.into_iter().skip(1).try_for_each(|w| self.target(state, w, How::Change)) } else { Ok(()) } }
            "openssl" => {
                const PARTS: &[&str] = &["s_client", "x509", "version", "req", "rsa", "pkey", "ec", "dgst", "sha256", "sha1", "sha512", "md5", "rand", "verify", "crl", "ciphers", "asn1parse", "base64", "genrsa", "help"];
                let Some((part, rest)) = a.split_first().filter(|(part, _)| PARTS.contains(part)) else { return ask("Shibboleet does not know this use of openssl") };
                if *part == "s_client" { self.sends("openssl", rest, segment, state)?; }
                let p = self.take(name, rest, segment)?;
                p.all(&["-out", "-keyout"]).into_iter().try_for_each(|w| self.target(state, w, How::Change))
            }
            "gzip" | "gunzip" | "pigz" | "unpigz" | "bzip2" | "bunzip2" | "lbzip2" | "xz" | "unxz" | "lzma" | "unlzma" | "zstd" | "unzstd" | "lz4" | "unlz4" | "compress" | "uncompress" => {
                let p = self.take(name, a, segment)?;
                if p.all(&["S", "--suffix"]).iter().any(|s| s.contains('/')) { return ask("writes the file somewhere else"); }
                for to in p.all(&["o"]) { self.target(state, to, How::Change)?; }
                if p.has(&["c", "l", "t", "--stdout", "--to-stdout", "--list", "--test"]) { return Ok(()); }
                p.words.into_iter().try_for_each(|w| self.target(state, w, How::Change))
            }
            "zip" => self.take(name, a, segment)?.words.first().map_or(Ok(()), |w| self.target(state, w, How::Change)),
            "unzip" => {
                let p = self.take(name, a, segment)?;
                if p.has(&["l", "p", "t", "v", "Z", "z", "c"]) { return Ok(()); }
                let to = p.all(&["d"]).last().copied().unwrap_or(".");
                self.unpacks(to, state)
            }
            "7z" | "7za" | "7zr" => if a.first().is_some_and(|x| matches!(*x, "l" | "t")) { Ok(()) } else { ask("packs or unpacks files") },
            "tar" | "gtar" | "bsdtar" => self.archive(name, a, segment, state),
            "split" | "csplit" => ask("writes many files"),
            "find" => self.find(a, segment, state, depth),
            "ssh" => self.other_server(a, segment, state, depth),
            "scp" | "rsync" => { let p = self.take(name, a, segment)?; self.copy_far(name, &p, state) }
            "sftp" | "ftp" | "lftp" | "telnet" | "socat" | "ncat" => ask(format!("{name} talks to another computer in a way Shibboleet cannot look into")),
            "git" => self.git(a, segment, state),
            "docker" | "podman" | "nerdctl" | "docker-compose" | "podman-compose" => self.containers(name, a, segment, state, depth),
            "kubectl" | "oc" => self.cluster(a, segment, state, depth),
            "systemctl" | "service" | "rc-service" => ask("changes services"),
            "ip" | "ifconfig" | "route" | "nmcli" => ask("changes the network"),
            "apt" | "apt-get" | "dnf" | "yum" | "microdnf" => {
                let p = self.take(name, a, segment)?;
                if matches!(p.words.as_slice(), ["update" | "makecache"]) && !name.ends_with("yum") { Ok(()) } else { ask("changes installed packages") }
            }
            _ if PROJECT.contains(&name) => self.project(name, a, state),
            // They start whatever they are told to, so allowing the name would allow everything.
            "npx" | "bunx" | "uvx" | "tmux" | "gdb" | "lldb" | "ansible" | "ansible-playbook" | "vim" if matches!(a, ["--version"]) => Ok(()),
            "npx" | "bunx" | "uvx" | "tmux" | "screen" | "gdb" | "lldb" | "ansible" | "ansible-playbook" | "crontab" | "at" | "batch" | "mail" | "sendmail" | "vim" | "vi" | "nano" | "emacs" | "wasmtime" | "qemu-system-x86_64" | "x" | "dtach" | "byobu" => ask(format!("{name} can start any other program")),
            _ if forms::known(name) => ask(format!("Shibboleet does not know this use of {name}; it could change something")),
            _ if self.allowed.iter().any(|x| x == name) => Ok(()),
            _ => Err(Doubt { why: format!("Shibboleet does not know what {} does", short(name)), offer: Offer::Program(name.to_owned()), script: None }),
        }
    }

    /// Parts of the shell itself.
    fn builtin(&self, name: &str, a: &[&str], segment: &Segment, state: &mut State, depth: usize) -> Option<Check> {
        let unknown = |name: &str| ask(format!("Shibboleet does not know this use of {name}"));
        let binds = |state: &mut State, names: Vec<&str>| names.into_iter().try_for_each(|n| { self.subscript(n, state)?; bind(state, n) });
        Some(match name {
            "((" | ":" | "true" | "false" => Ok(()),
            "[[" => {
                for (at, op) in a.iter().enumerate() {
                    if ["-eq", "-ne", "-lt", "-le", "-gt", "-ge"].contains(op) {
                        for side in [at.checked_sub(1), Some(at + 1)].into_iter().flatten().filter_map(|i| a.get(i)) {
                            if let Err(doubt) = self.sum_of_text(side, &mut state.clone()) { return Some(Err(doubt)); }
                        }
                    }
                    if *op == "-v" { if let Err(doubt) = self.subscript(a.get(at + 1).copied().unwrap_or_default(), state) { return Some(Err(doubt)); } }
                }
                Ok(())
            }
            "test" | "[" => match a.iter().position(|x| *x == "-v") { Some(at) => self.subscript(a.get(at + 1).copied().unwrap_or_default(), state), None => Ok(()) },
            "let" => a.iter().try_for_each(|x| self.sum_of_text(x, state)),
            "read" | "mapfile" | "readarray" => {
                let spec = if name == "read" { "rse a: d: i: n: N: p: t: u: k?" } else { "t d: n: O: s: u:" };
                let Ok((p, _)) = Spec::new(spec).parse(a, false) else { return Some(unknown(name)) };
                binds(state, p.words.iter().copied().chain(p.all(&["a"])).collect())
            }
            "printf" => match a {
                ["-v", to, ..] => binds(state, vec![to]),
                [first, ..] if first.starts_with("-v") => unknown(name),
                _ => Ok(()),
            },
            "getopts" => a.get(1).map_or(Ok(()), |n| binds(state, vec![n])),
            "wait" => if a.iter().any(|x| x.starts_with("-p")) { unknown(name) } else { Ok(()) },
            "unset" => {
                if a.iter().any(|x| x.starts_with('-') && *x != "-v") { return Some(ask("takes a name away, which can then mean a program")); }
                a.iter().filter(|x| !x.starts_with('-')).try_for_each(|n| { self.subscript(n, state)?; state.assign(n, Some(vec![String::new()]), segment.sure); Ok(()) })
            }
            "set" => {
                if !reads("set", a) && !a.iter().all(|x| x.starts_with('-') && x[1..].chars().all(|c| "euxfvEo".contains(c)) || matches!(*x, "pipefail" | "errexit" | "nounset" | "xtrace" | "noglob" | "errtrace")) { return Some(unknown(name)); }
                if segment.sure && (a.iter().any(|x| x.starts_with('-') && x.contains('e')) || a.contains(&"errexit")) { state.strict = true; }
                if a.iter().any(|x| x.starts_with('+') && x.contains('e') || *x == "+o") { state.strict = false; }
                Ok(())
            }
            "shopt" => if a.iter().any(|x| matches!(*x, "interactive_comments" | "expand_aliases" | "extglob" | "extdebug" | "lastpipe" | "sourcepath" | "cdable_vars" | "autocd")) { unknown(name) } else { Ok(()) },
            "export" | "declare" | "local" | "readonly" | "typeset" => {
                if name != "export" && matches!(a.first(), Some(&("-f" | "-F" | "-p"))) { return Some(Ok(())); }
                if a.iter().any(|x| x.starts_with(['-', '+']) && !x[1..].chars().all(|c| "xragAlup".contains(c))) { return Some(ask(format!("Shibboleet cannot tell what this {name} changes"))); }
                for word in a.iter().filter(|w| !w.starts_with(['-', '+'])) {
                    let (var, value) = word.split_once('=').unwrap_or((word, "\u{0}"));
                    if let Err(doubt) = self.subscript(var, state) { return Some(Err(doubt)); }
                    if var.contains(['$', '`', '\u{1}']) { return Some(ask("Shibboleet cannot tell which variable is set")); }
                    if (word.contains('=') || var != "PATH") && steers_programs(var, value) && !only_for_projects(var) { return Some(ask(format!("setting {var} can make another program run"))); }
                    if value.contains("$(") || value.contains('`') { return Some(ask(format!("{var} gets a text with a command in it, which the shell could run later"))); }
                    if word.contains('=') { let value = state.expand(value, self.home.as_deref()); state.assign(var.trim_end_matches('+'), value.filter(|_| !var.ends_with('+')), segment.sure); }
                    else if name != "export" { state.assign(var, Some(vec![String::new()]), segment.sure); }
                }
                Ok(())
            }
            "alias" => a.iter().filter_map(|x| x.split_once('=')).try_for_each(|(alias, value)| {
                // alias ls='ls --color' stays the same program; anything else would hide one.
                let same = value.split_whitespace().next() == Some(alias) && !value.contains([';', '&', '|', '\n', '$', '`']);
                if !same { self.define(&mut state.clone(), alias, false)?; }
                self.frozen(value, segment, state)?;
                self.walk(value, &mut state.clone(), depth + 1)
            }),
            "trap" => {
                if a.iter().skip(1).any(|x| !matches!(x.trim_start_matches("SIG"), "EXIT" | "INT" | "TERM" | "HUP" | "QUIT" | "ERR" | "PIPE" | "0" | "1" | "2" | "3" | "13" | "15")) { return Some(ask("runs something after every command")); }
                a.first().filter(|x| **x != "-").map_or(Ok(()), |code| self.frozen(code, segment, state).and_then(|()| self.walk(code, &mut State { mixed: true, ..state.clone() }, depth + 1)))
            }
            // The line that Shibboleet wraps around a command is not for the agent to see.
            "history" | "fc" => ask("shows or changes the command history"),
            "hash" => if a.is_empty() || a == ["-r"] { Ok(()) } else { unknown(name) },
            "coproc" | "enable" | "bind" | "complete" | "compgen" | "compopt" | "emulate" | "zmodload" | "autoload" | "functions" => ask(format!("Shibboleet does not know this use of {name}")),
            _ => return None,
        })
    }

    /// name[…]: the shell calculates what is in the brackets.
    fn subscript(&self, name: &str, state: &State) -> Check {
        match name.split_once('[') { Some((_, rest)) => self.sum_of_text(rest.split_once(']').map_or(rest, |(inside, _)| inside), &mut state.clone()), None => Ok(()) }
    }

    fn unpacks(&self, to: &str, state: &mut State) -> Check {
        self.target(state, &format!("{}/unpacked", to.trim_end_matches('/')), How::Change)?;
        // The archive can hold links that lead elsewhere.
        self.brings_links(to, state);
        self.brings_project(to, state);
        Ok(())
    }

    fn brings_project(&self, to: &str, state: &mut State) {
        let all = state.expand(to, self.home.as_deref()).and_then(|p| p.iter().map(|p| self.full(state, p)).collect::<Option<Vec<_>>>());
        state.brought.extend(all.map_or_else(|| vec!["/".to_owned()], |p| p.concat()));
    }

    fn brings_links(&self, to: &str, state: &mut State) {
        let all = state.expand(to, self.home.as_deref()).and_then(|p| p.iter().map(|p| self.full(state, p)).collect::<Option<Vec<_>>>());
        state.linked.extend(all.map_or_else(|| vec!["/".to_owned()], |p| p.concat()));
    }

    fn interpreted(&self, name: &str, a: &[&str], segment: &Segment, state: &mut State, depth: usize) -> Check {
        if matches!(a, ["--version" | "-V" | "-v" | "--help" | "-h" | "version" | "-version"]) { return if a == ["-v"] && SHELLS.contains(&name) { ask(format!("opens {name}")) } else { Ok(()) }; }
        let unknown = |option: &str| Doubt::plain(format!("Shibboleet does not know the option {} of {name}", short(option)));
        state.acted = state.acted || state.wrote;
        if SHELLS.contains(&name) {
            let child = |state: &State| State { acted: true, vars: Default::default(), unknown: Default::default(), functions: Default::default(), fallback: None, strict: false, mixed: false, ..state.clone() };
            let (p, at) = Spec::new("euxvfnlcE o: --norc --noprofile --posix").parse(a, true).map_err(|o| unknown(&o))?;
            if p.all(&["o"]).iter().any(|o| !["pipefail", "errexit", "nounset", "xtrace", "noglob", "posix"].contains(o)) { return Err(unknown("-o")); }
            let rest = &a[at..];
            // Only read, not run; +n would take that back.
            if p.has(&["n"]) { return if rest.first().is_some_and(|w| !w.starts_with('+')) { Ok(()) } else { ask("Shibboleet cannot tell what the shell checks") }; }
            if p.has(&["c"]) {
                let Some(code) = rest.first() else { return ask("the code is missing") };
                self.frozen(code, segment, state)?;
                return self.walk(code, &mut child(state), depth + 1);
            }
            if let Some(file) = rest.first().filter(|f| **f != "-") { return if file.starts_with('+') { Err(unknown(file)) } else { self.script(state, file, "sh") }; }
            if segment.heredocs.is_empty() || segment.redirects.iter().any(|(op, _)| op.starts_with('<')) { return ask(format!("opens {name}, and Shibboleet cannot see what will run in it")); }
            return segment.heredocs.iter().try_for_each(|body| self.frozen(body, segment, state).and_then(|()| self.walk(body, &mut child(state), depth + 1)));
        }
        let language = interpreter(name).unwrap_or(name);
        let spec = match language {
            "python" => "uBIsSEOqP W: X: c! m!",
            "perl" => "nwlapWtTcs0? i? F: M: e: E:",
            "ruby" => "nplawcWs e: i?",
            "node" | "nodejs" => "ic e: p: --eval: --print: --check --no-warnings --input-type: --max-old-space-size: --test --harmony",
            "php" => "nqlmid: r: f: B: R: E:",
            _ => return ask(format!("Shibboleet cannot look into {name} code")),
        };
        let (p, at) = Spec::new(&spec.replace("mid:", "mi")).parse(a, true).map_err(|o| unknown(&o))?;
        let rest = &a[at..];
        let mut codes: Vec<&str> = p.all(&["e", "E", "p", "r", "B", "R", "--eval", "--print"].iter().copied().filter(|n| !(*n == "p" && matches!(language, "perl" | "ruby"))).collect::<Vec<_>>());
        // python3 -I only knows the modules that are installed.
        let alone = language == "python" && p.has(&["I", "P"]);
        if language == "python" {
            if let Some(module) = p.all(&["m"]).first() {
                // The tools of a project run what the project says anyway; only the tool itself must be the real one.
                if PROJECT.contains(module) || *module == "unittest" { self.real_tool(module, state)?; }
                else if !alone { self.unshadowed("python", vec!["runpy".into(), module.split('.').next().unwrap_or(module).to_owned()], Vec::new(), state)?; }
                return match *module {
                    "json.tool" => if positional(rest, &["--indent"]).len() > 1 { ask("writes a file") } else { Ok(()) },
                    "platform" | "site" | "sysconfig" | "py_compile" | "compileall" | "this" | "tabnanny" | "ast" | "tokenize" | "dis" => Ok(()),
                    "venv" => {
                        if starts(rest, &["--clear", "--upgrade"]) { return ask("empties a folder first"); }
                        rest.iter().filter(|x| !x.starts_with('-')).try_for_each(|w| self.target(state, w, How::Change))
                    }
                    "pip" if forms::looks("pip", rest) => Ok(()),
                    tool if PROJECT.contains(&tool) || tool == "unittest" => self.project(if tool == "unittest" { "python3 -m unittest" } else { tool }, rest, state),
                    module => ask(format!("runs the Python module {module}")),
                };
            }
            codes.extend(p.all(&["c"]));
        }
        if language == "perl" && p.all(&["M"]).iter().any(|m| !m.chars().next().is_some_and(char::is_alphabetic) || strange_code("perl", &format!("use {};", m.split('=').next().unwrap_or(m))).is_some()) { return ask("the code loads a module Shibboleet does not know"); }
        if matches!(language, "php") && p.has(&["l", "m", "i"]) || language == "node" && p.has(&["c", "--check"]) || matches!(language, "perl" | "ruby") && p.has(&["c"]) && language != "perl" { return Ok(()); }
        if matches!(language, "perl" | "ruby") && p.has(&["i"]) { for file in rest { self.target(state, file, How::Change)?; } }
        let judge = |state: &mut State, text: &str| {
            self.frozen(text, segment, state)?;
            if let Some(why) = strange_code(language, text) { return ask(why); }
            if !alone { self.unshadowed(language, if language == "python" { python_modules(text) } else { Vec::new() }, data_files(language, text), state)?; }
            state.kept.then(|| super::hidden_code::makes_unseen(language, text)).flatten().map_or(Ok(()), ask)
        };
        if !codes.is_empty() {
            for code in codes { judge(state, code)?; }
            state.acted = true;
            return Ok(());
        }
        if let Some(file) = rest.first().or(p.all(&["f"]).first()).filter(|f| **f != "-") { return self.script(state, file, language); }
        if segment.heredocs.is_empty() { return ask(format!("opens {name}, and Shibboleet cannot see what will run in it")); }
        segment.heredocs.iter().try_for_each(|body| judge(state, body))
    }

    /// Python looks for modules in the current folder first, where the agent can write, and
    /// Node takes ./x.json for code if it is not an ordinary file. What lies there already
    /// is looked at later; here it is about what the command itself puts there.
    fn unshadowed(&self, language: &str, names: Vec<String>, data: Vec<String>, state: &mut State) -> Check {
        use super::loaded_code::{built_in, in_library, is_python, takes_a_place};
        let modules = language == "python" && !names.iter().all(|m| built_in(m));
        if !modules && data.is_empty() { return Ok(()); }
        let Some(folders) = self.full(state, ".") else { return ask("Shibboleet cannot tell in which folder the code looks for modules") };
        let near = |f: &String, folder: &str| f == "/" || f == folder || under(folder, &[f.as_str()]);
        for folder in folders {
            if state.brought.iter().chain(&state.linked).any(|f| near(f, &folder) || under(f, &[folder.as_str()])) { return ask(format!("an earlier part of the command may have put code into {folder}, which the code would load")); }
            let strange = names.iter().any(|m| !in_library(m));
            let found = self.written.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|(_, how)| how.writes() && *how != How::Delete).find(|(path, how)| {
                if near(path, &folder) { return *how != How::Create; }
                let Some(rest) = path.strip_prefix(folder.trim_end_matches('/')).and_then(|r| r.strip_prefix('/')) else { return false };
                let first = rest.split('/').next().unwrap_or(rest);
                modules && (has_glob(first) || takes_a_place(first, &names) || strange && is_python(first)) || data.iter().any(|d| super::command_risk::normalized(&format!("{folder}/{d}")) == *path && *how == How::Create)
            }).map(|(path, _)| path.clone());
            if let Some(path) = found { return ask(format!("the code would load {path}, which the command itself writes")); }
            if modules { self.load(Loaded::Modules { folder: folder.clone(), names: names.clone() }); }
            for file in &data { self.load(Loaded::Data(super::command_risk::normalized(&format!("{folder}/{file}")))); }
        }
        Ok(())
    }

    fn real_tool(&self, module: &str, state: &mut State) -> Check {
        for file in [format!("{module}.py"), format!("{module}/__init__.py")] {
            let Some(paths) = self.full(state, &file) else { return ask(format!("Shibboleet cannot tell which {module} the code loads")) };
            let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
            for path in paths {
                if written.iter().any(|(p, how)| *p == path && *how != How::Absent) { return ask(format!("the code loads {path}, which the command itself writes")); }
                written.push((path, How::Absent));
            }
        }
        Ok(())
    }

    fn database(&self, name: &str, a: &[&str], segment: &Segment, state: &mut State) -> Check {
        let p = self.take(name, a, segment)?;
        if name == "redis-cli" {
            for word in &p.words { self.frozen(word, segment, state)?; }
            if segment.piped_in || p.has(&["x"]) || !segment.heredocs.is_empty() { return ask("Shibboleet cannot see what Redis gets"); }
            let upper: Vec<String> = p.words.iter().map(|w| w.to_ascii_uppercase()).collect();
            let looks = ["GET", "MGET", "HGET", "HMGET", "HGETALL", "HKEYS", "HLEN", "KEYS", "SCAN", "HSCAN", "SSCAN", "ZSCAN", "INFO", "TTL", "PTTL", "TYPE", "LLEN", "LRANGE", "SMEMBERS", "SCARD", "SISMEMBER", "ZRANGE", "ZCARD", "ZSCORE", "DBSIZE", "PING", "EXISTS", "STRLEN", "TIME", "XLEN", "XRANGE", "XINFO", "OBJECT", "ROLE", "LASTSAVE"];
            let two = [("SLOWLOG", "GET"), ("CLIENT", "LIST"), ("MEMORY", "USAGE"), ("MEMORY", "STATS"), ("LATENCY", "LATEST"), ("CLUSTER", "INFO"), ("CLUSTER", "NODES")];
            let ok = upper.first().is_some_and(|f| looks.contains(&f.as_str()) || two.iter().any(|(x, y)| x == f && upper.get(1).is_some_and(|s| s == y)));
            let quiet = p.words.is_empty() && p.has(&["--stat", "--bigkeys", "--latency", "--latency-history", "--memkeys", "--hotkeys", "--scan"]);
            return if ok || quiet { Ok(()) } else { ask("changes data in Redis") };
        }
        let texts = sql_texts(name, &p.plain(), segment);
        for text in &texts { self.frozen(text, segment, state)?; }
        if name == "psql" && p.has(&["l", "--list"]) && texts.is_empty() || p.has(&["--version", "--help", "-version"]) { return Ok(()); }
        if matches!(name, "mongo" | "mongosh") {
            if p.words.iter().any(|w| w.ends_with(".js")) { return ask(format!("{name} runs a file nobody has seen")); }
            let all: Vec<&str> = p.all(&["--eval"]).into_iter().chain(segment.heredocs.iter().map(String::as_str)).collect();
            if all.is_empty() { return ask(format!("opens {name}, and Shibboleet cannot see what will be typed into it")); }
            return if all.iter().all(|t| mongo_only_reads(t)) { Ok(()) } else { ask("the database code may change data") };
        }
        if name == "psql" && p.all(&["d", "--dbname"]).iter().chain(p.words.iter()).any(|w| w.contains('=') && !w.split(['?', '&', ' ']).filter(|x| x.contains('=')).all(|x| ["host=", "port=", "dbname=", "user=", "password=", "sslmode=", "connect_timeout=", "application_name="].iter().any(|k| x.starts_with(k)))) { return ask("the address of the database names files or options"); }
        // The first plain word of sqlite3 is the file.
        let texts: Vec<&str> = if name == "sqlite3" { p.words.iter().skip(1).copied().chain(segment.heredocs.iter().map(String::as_str)).collect() }
            else { p.all(&["c", "e", "q", "Q", "--command", "--execute", "--query"]).into_iter().chain(segment.heredocs.iter().map(String::as_str)).collect() };
        for text in &texts { self.frozen(text, segment, state)?; }
        if texts.is_empty() { return ask(format!("opens {name}, and Shibboleet cannot see what will be typed into it")); }
        if name == "sqlcmd" && texts.iter().any(|t| t.contains("!!") || t.contains(':') || t.to_ascii_lowercase().split_whitespace().any(|w| w == "go")) { return ask("sqlcmd can start programs"); }
        if texts.iter().all(|t| sql_only_reads(t)) { Ok(()) } else { ask("the SQL may change data") }
    }

    fn download(&self, name: &str, a: &[&str], segment: &Segment, state: &mut State) -> Check {
        let p = self.take(name, a, segment)?;
        if p.has(&["--version", "--help", "V"]) && p.words.is_empty() { return Ok(()); }
        let curl = name == "curl";
        let mut urls = p.words.clone();
        urls.extend(p.all(&["--url"]));
        if p.has(&["--proto", "--proto-default"]) && p.all(&["--proto", "--proto-default"]).iter().any(|v| v.trim_start_matches('=') != "https") { return ask("uses another kind of address than http"); }
        let mut local = !urls.is_empty() && !p.has(&["--resolve", "L", "--location"]) || !urls.is_empty() && !p.has(&["--resolve"]) && !p.has(&["d", "F", "T", "--data", "--json", "--form"]);
        for url in &urls {
            let lower = url.to_ascii_lowercase();
            let rest = match lower.split_once("://") { Some(("http" | "https", rest)) => rest, Some(_) => return ask("uses another kind of address than http"), None => lower.as_str() };
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            if host.contains('@') { return ask("the address hides the name of the server behind a user name"); }
            let (bare, port) = if host.starts_with('[') { host.split_once(']').map_or((host, ""), |(h, p)| (h, p.trim_start_matches(':'))) } else { host.split_once(':').unwrap_or((host, "")) };
            let bare = bare.trim_start_matches('[');
            let numeric = !bare.is_empty() && bare.chars().all(|c| c.is_ascii_digit()) || bare.starts_with("0x") || bare.split('.').any(|part| part.len() > 1 && part.starts_with('0') && part.chars().all(|c| c.is_ascii_hexdigit() || c == 'x'));
            if numeric || bare.starts_with("169.254.") || bare.starts_with("fe80") || bare.starts_with("fd00:ec2") || bare.contains("::ffff:") || ["metadata.google.internal", "metadata", "100.100.100.200", "instance-data"].contains(&bare.trim_end_matches('.')) { return ask("asks the cloud provider for the keys of this server"); }
            if matches!(port, "2375" | "2376" | "10250" | "2379" | "6443") { return ask("controls containers or the cluster over the network"); }
            local &= matches!(bare, "localhost" | "127.0.0.1" | "::1") && !port.contains('$');
        }
        let method = p.all(&["X", "--request", "--method"]);
        if method.iter().any(|m| m.eq_ignore_ascii_case("delete") || m.contains('$') || m.contains(SUBST)) { return ask("asks a server to delete something"); }
        if !local { self.sends(name, a, segment, state)?; }
        // Services on the server itself are often open to everybody who is logged in.
        let changes = method.iter().any(|m| !matches!(m.to_ascii_uppercase().as_str(), "GET" | "HEAD" | "OPTIONS")) || p.has(&["d", "F", "--data", "--data-raw", "--data-binary", "--data-ascii", "--data-urlencode", "--json", "--form", "--form-string", "--post-data", "--body-data"]) && !p.has(&["G", "--get"]);
        if local && changes {
            const ADMIN: &[&str] = &["admin", "shutdown", "delete", "_settings", "_cluster", "drop", "purge", "flush", "restart", "reset", "destroy", "wipe", "config", "/v1/agent", "/v1/kv", "actuator", "stop", "remove"];
            const PORTS: &[&str] = &[":9200", ":9300", ":2019", ":8500", ":8200", ":5984", ":15672", ":9000", ":9443", ":8001", ":8086", ":9090", ":9093", ":4646", ":2375", ":6333", ":7700", ":8983"];
            if urls.iter().any(|u| ADMIN.iter().any(|x| u.to_ascii_lowercase().contains(x)) || PORTS.iter().any(|x| u.contains(x))) { return ask("changes a service on this server"); }
        }
        if p.has(&["T", "--upload-file"]) && curl { return ask("sends a file from this server"); }
        let from_file = p.options.iter().any(|(n, v)| {
            let Some(v) = v else { return false };
            match n.as_str() {
                "d" | "--data" | "--data-binary" | "--data-ascii" | "--json" if curl => v.starts_with('@') && !(*v == "@-" && (state.feeds || !segment.heredocs.is_empty())),
                "--data-urlencode" => v.split('=').next().is_some_and(|x| x.contains('@')),
                "F" | "--form" => v.contains("=@") || v.contains("=<"),
                "H" | "--header" | "w" | "--write-out" => curl && v.starts_with('@'),
                "b" | "--cookie" => curl && !v.contains('='),
                _ => false,
            }
        });
        if from_file && (!local || p.has(&["L", "--location"])) { return ask("sends a file from this server"); }
        if p.all(&["w", "--write-out"]).iter().any(|v| v.contains("%output")) { return ask("curl writes a file nobody has named"); }
        state.acted = true;
        let folder = p.all(&["P", "--directory-prefix", "--output-dir"]).last().copied().unwrap_or(".").trim_end_matches('/').to_owned();
        let inside = |file: &str| if folder == "." || file.starts_with('/') { file.to_owned() } else { format!("{folder}/{file}") };
        let mut to: Vec<String> = p.all(if curl { &["o", "--output", "c", "--cookie-jar", "D", "--dump-header", "--stderr"] } else { &["O", "--output-document", "o", "a", "--output-file", "--append-output"] }).into_iter().map(|f| if curl { inside(f) } else { f.to_owned() }).collect();
        let named = if curl { p.has(&["O", "--remote-name", "--remote-name-all"]) } else { !p.has(&["O", "--output-document", "--spider"]) && !urls.is_empty() };
        if named {
            if p.has(&["J", "--remote-header-name", "--content-disposition", "--trust-server-names"]) { return ask("the other server chooses the name of the file"); }
            for url in &urls {
                let path = url.split_once("://").map_or(*url, |(_, r)| r).split(['?', '#']).next().unwrap_or_default();
                let file = path.split_once('/').map_or("", |(_, r)| r).rsplit('/').next().unwrap_or_default();
                to.push(inside(if file.is_empty() { "index.html" } else { file }));
            }
        }
        if p.has(&["r", "--recursive", "p", "--page-requisites"]) { to.push(inside("unpacked/x")); }
        for file in to { self.target(state, &file, How::Change)?; }
        Ok(())
    }

    fn copy(&self, name: &str, p: &Parsed, state: &mut State) -> Check {
        if special_mode(p) { return ask("gives a file more rights than usual"); }
        if p.all(&["S", "--suffix"]).iter().any(|s| s.contains('/')) { return ask("the ending for old files leads elsewhere"); }
        let mut files = p.words.clone();
        let to = match p.all(&["t", "--target-directory"]).last() {
            Some(to) => format!("{to}/"),
            None if name == "ln" && files.len() == 1 => "./".into(),
            None => match files.pop() { Some(to) => to.to_owned(), None => return Ok(()) },
        };
        if name == "ln" {
            for from in &files {
                let all = state.expand(from, self.home.as_deref()).and_then(|p| p.iter().map(|p| self.full(state, p)).collect::<Option<Vec<_>>>()).map(|p| p.concat());
                // A link would make a later change land there.
                let Some(all) = all else { return ask(format!("makes a link to {}", short(from))) };
                for p in all { if is_system_path(&p) || self.file(&p, How::Change).is_err() { return ask(format!("makes a link to {p}, so a later change could land there")); } }
                if from.contains("..") { return ask(format!("makes a link to {}, which can lead anywhere", short(from))); }
            }
        }
        let how = if name != "ln" || p.has(&["f", "--force"]) { How::Change } else { How::Create };
        let into = to.ends_with('/') || to == "." || to == ".." || files.len() > 1;
        for from in &files {
            let own = basename(from.trim_end_matches('/'));
            // The file may also land inside the folder under its own name.
            if is_login_file(&format!("/{own}")) { return ask(format!("copies {}, which runs at login", short(from))); }
            if into { self.target(state, &format!("{}/{own}", to.trim_end_matches('/')), how)?; }
            if name == "mv" { self.target(state, from, How::Change)?; }
        }
        if !into { self.target(state, &to, how)?; }
        if name == "mv" || name == "cp" && p.has(&["a", "r", "R", "--archive", "--recursive"]) { self.brings_project(&to, state); }
        if name != "install" && (name != "cp" || p.has(&["a", "d", "P", "r", "R", "--archive", "--recursive", "--no-dereference"])) { self.brings_links(&to, state); }
        Ok(())
    }

    fn archive(&self, name: &str, a: &[&str], segment: &Segment, state: &mut State) -> Check {
        let Some((first, rest)) = a.split_first() else { return Ok(()) };
        // tar xzf a.tgz: letters without -, and their values behind them.
        let mut old: Vec<String> = Vec::new();
        if !first.starts_with('-') {
            let mut rest = rest.iter();
            for c in first.chars() {
                old.push(format!("-{c}"));
                if "fCXKbHVgTIF".contains(c) { let Some(value) = rest.next() else { return ask("Shibboleet cannot tell where the archive goes") }; old.push((*value).to_owned()); }
            }
            old.extend(rest.map(|w| (*w).to_owned()));
        }
        let old = strings(&old);
        let p = self.take(name, if old.is_empty() { a } else { &old }, segment)?;
        const PACKERS: &[&str] = &["zstd", "xz", "gzip", "pigz", "bzip2", "lbzip2", "pbzip2", "lz4", "lzma", "pixz", "zstd -T0", "xz -T0", "pigz -9", "gzip -9", "zstd -19", "xz -9"];
        if p.all(&["I", "--use-compress-program"]).iter().any(|c| !PACKERS.contains(c)) { return ask("tar starts another program"); }
        if p.has(&["P", "--absolute-names"]) { return ask("tar deletes files, starts a program or writes anywhere"); }
        let to = p.all(&["C", "--directory"]);
        if p.has(&["x", "--extract", "--get"]) {
            if p.has(&["--transform", "--xform"]) { return ask("changes the names of the files it writes"); }
            if p.has(&["O", "--to-stdout"]) { return Ok(()); }
            for folder in if to.is_empty() { vec!["."] } else { to } { self.unpacks(folder, state)?; }
            return Ok(());
        }
        if p.has(&["t", "--list", "d", "--diff", "--compare"]) { return Ok(()); }
        if !p.has(&["c", "--create"]) { return ask("changes an archive"); }
        match p.all(&["f", "--file"]).last() {
            Some(file) if file.contains(':') => ask("sends the archive to another computer"),
            Some(file) => self.target(state, file, How::Change),
            None => Ok(()),
        }
    }

    fn find(&self, a: &[&str], segment: &Segment, state: &mut State, depth: usize) -> Check {
        let mut rest = Vec::new();
        let mut i = 0;
        while i < a.len() {
            if !matches!(a[i], "-exec" | "-execdir" | "-ok" | "-okdir") { rest.push(a[i]); i += 1; continue; }
            let from = i + 1;
            // + ends the command only behind {}.
            let Some(end) = (from..a.len()).find(|n| a[*n] == ";" || a[*n] == "+" && a[*n - 1] == "{}") else { return ask("Shibboleet cannot tell where the command of find ends") };
            let inner = &a[from..end];
            i = end + 1;
            let Some((name, args)) = inner.split_first() else { return ask("the command of find is missing") };
            if SHELLS.contains(name) {
                // sh -c '…' {}: the code sees the file as $1, which it cannot write to unnoticed.
                if inner.iter().any(|w| w.contains("{}") && *w != "{}") { return ask("puts file names into the code of a shell"); }
                for word in inner { self.frozen(word, segment, state)?; }
                self.walk(&quoted(inner), &mut state.clone(), depth + 1)?;
            } else if name.contains('/') || !reads(name, args) || matches!(*name, "date" | "uniq" | "xmllint") {
                return ask(format!("starts {} for every file it finds", short(name)));
            }
        }
        if reads("find", &rest) { Ok(()) } else { ask("find deletes or writes files, or gets an option Shibboleet does not know") }
    }

    fn other_server(&self, a: &[&str], segment: &Segment, state: &mut State, depth: usize) -> Check {
        let p = self.take("ssh", a, segment)?;
        for option in p.all(&["o"]) {
            const FINE: &[&str] = &["batchmode", "connecttimeout", "stricthostkeychecking", "port", "user", "loglevel", "serveraliveinterval", "serveralivecountmax", "passwordauthentication", "pubkeyauthentication", "preferredauthentications", "identityfile", "identitiesonly", "connectionattempts", "compression", "hostkeyalgorithms", "kexalgorithms", "ciphers", "macs", "pubkeyacceptedalgorithms", "addressfamily", "numberofpasswordprompts", "kbdinteractiveauthentication", "requesttty", "tcpkeepalive", "clearallforwardings", "forwardagent", "forwardx11"];
            let (key, value) = option.split_once(['=', ' ']).unwrap_or((option, ""));
            let key = key.trim().to_ascii_lowercase();
            let off = value.trim().eq_ignore_ascii_case("no");
            if matches!(key.as_str(), "forwardagent" | "forwardx11") && !off { return ask("opens a way back from the other server"); }
            if matches!(key.as_str(), "userknownhostsfile" | "globalknownhostsfile") { self.target(state, value, How::Change)?; continue; }
            if !FINE.contains(&key.as_str()) { return ask("ssh gets a setting that can start programs or open tunnels"); }
        }
        if p.has(&["V", "Q"]) && p.words.is_empty() { return Ok(()); }
        let Some((_, rest)) = p.words.split_first() else { return ask("opens a shell on another server") };
        // Options may also stand behind the host.
        let (more, at) = Spec::new("tTnqCNv46 p: l: i: b:").parse(rest, true).map_err(|_| Doubt::plain("ssh gets a setting Shibboleet cannot look into"))?;
        let rest = &rest[at..];
        if p.has(&["N"]) || more.has(&["N"]) || rest.is_empty() && segment.heredocs.is_empty() { return ask("opens a shell on another server"); }
        for word in rest { self.frozen(word, segment, state)?; }
        if rest.is_empty() { return segment.heredocs.iter().try_for_each(|body| self.elsewhere(body, depth)); }
        self.elsewhere(&rest.join(" "), depth)
    }

    fn copy_far(&self, name: &str, p: &Parsed, state: &mut State) -> Check {
        let mut files = p.words.clone();
        let Some(to) = files.pop() else { return Ok(()) };
        let far = |w: &str| w.contains("://") || w.split_once(':').is_some_and(|(host, _)| !host.contains('/') && !host.is_empty());
        if far(to) { return ask(format!("sends files from this server to {}", short(to.split(':').next().unwrap_or(to)))); }
        if files.is_empty() { return Ok(()); }
        if name == "rsync" && p.has(&["n", "--dry-run", "--list-only"]) { return Ok(()); }
        for from in &files {
            let own = basename(from.trim_end_matches('/').rsplit(':').next().unwrap_or("x"));
            self.target(state, &if to.ends_with('/') || to == "." || files.len() > 1 { format!("{}/{own}", to.trim_end_matches('/')) } else { to.to_owned() }, How::Change)?;
        }
        self.brings_links(to, state);
        self.brings_project(to, state);
        Ok(())
    }

    fn git(&self, a: &[&str], segment: &Segment, state: &mut State) -> Check {
        let head = self.take("git", a, segment)?;
        // The settings of a Git project can start programs, and here the agent writes them.
        let folders = state.expand(head.all(&["C", "--git-dir", "--work-tree"]).first().copied().unwrap_or("."), self.home.as_deref()).unwrap_or_default();
        let folders: Vec<String> = folders.iter().filter_map(|f| self.full(state, f)).flatten().collect();
        for setting in head.all(&["c"]) {
            let setting = setting.to_ascii_lowercase();
            let fine = ["user.name=", "user.email=", "color.", "core.quotepath=", "advice.", "safe.directory=", "core.autocrlf=", "log.", "column.", "init.defaultbranch=", "http.lowspeed", "gc.auto=", "pull.rebase=", "commit.gpgsign=false", "http.sslverify="].iter().any(|k| setting.starts_with(k)) || setting == "core.pager=cat";
            if !fine { return ask("-c changes a setting of git that can start programs"); }
        }
        let Some((sub, rest)) = head.words.split_first() else { return Ok(()) };
        if !matches!(*sub, "clone" | "version" | "ls-remote" | "help" | "init") {
            if folders.is_empty() { return ask("Shibboleet cannot tell in which project git works"); }
            if folders.iter().any(|f| is_temporary(f) || TEMPORARY.contains(&f.as_str())) { return ask("git follows the settings of a project in a temporary folder, where the agent can write what it likes"); }
            self.written.lock().unwrap_or_else(|e| e.into_inner()).extend(folders.iter().map(|f| (format!("{f}/HEAD"), How::Absent)));
            let near = |f: &String, g: &String| g == "/" || f == g || under(f, &[g.as_str()]) || under(g, &[f.as_str()]);
            if folders.iter().any(|f| state.brought.iter().any(|g| near(f, g))) { return ask("an earlier part of the command may have brought a Git project whose settings start programs"); }
            let looks = GIT_LOOKS.contains(sub) || matches!(*sub, "ls-files" | "fsck" | "config" | "reflog" | "remote" | "notes" | "lfs" | "hash-object" | "var") || only_looks("git", &[&[*sub][..], rest].concat());
            if !looks { for f in &folders { self.file(&format!("{f}/x"), How::Change)?; } }
            self.written.lock().unwrap_or_else(|e| e.into_inner()).extend(folders.iter().map(|f| (f.clone(), if looks { How::Project } else { How::ProjectWork })));
        }
        let with = |spec: &str| -> Result<Parsed<'_>, Doubt> {
            Spec::new(spec).parse(rest, false).map(|(p, _)| p).map_err(|option| Doubt::plain(format!("Shibboleet does not know the option {} of git {sub}", short(&option))))
        };
        let remote = |p: &Parsed| p.words.first().is_none_or(|w| w.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)));
        let elsewhere = || ask("reaches an address that is not a known remote");
        if matches!(*sub, "push" | "clone" | "fetch" | "pull" | "ls-remote") { self.sends("git", rest, segment, state)?; }
        match *sub {
            // Here -n and -m stand for something else, and -O starts a program.
            "grep" | "shortlog" => with(&GIT_SHOW.replace(" n:", " ").replace("zBCD", "zBCDn")).map(|_| ()),
            sub if GIT_LOOKS.contains(&sub) => with(GIT_SHOW).map(|_| ()),
            "fsck" => if rest.is_empty() { Ok(()) } else { ask("this use of git fsck can write files") },
            "help" => ask("git help can start a browser"),
            "format-patch" => if with(GIT_SHOW)?.has(&["--stdout"]) { Ok(()) } else { ask("writes many files") },
            "hash-object" | "var" | "verify-commit" if !rest.iter().any(|x| x.starts_with('-')) => Ok(()),
            "lfs" if matches!(rest, ["ls-files" | "env" | "status" | "version"]) => Ok(()),
            "symbolic-ref" if rest.len() == 1 && !rest[0].starts_with('-') => Ok(()),
            // git itself keeps patches inside of the project and out of .git.
            "apply" => {
                with("vp:3R --check --stat --numstat --summary --index --cached --3way --reverse --verbose --whitespace: --recount --directory: --exclude: --include:")?;
                if rest.iter().any(|x| x.starts_with("--directory") && (x.contains("=/") || x.contains(".."))) { return ask("changes files outside of the project"); }
                for f in &folders { self.brings_links(f, state); }
                Ok(())
            }
            "ls-remote" => { let p = with("htq --heads --tags --refs --quiet --symref --sort: --exit-code --get-url")?; if p.words.first().is_some_and(|u| u.contains("::") || u.starts_with('/')) { elsewhere() } else { Ok(()) } }
            "add" => with("AuNvfn --all --update --intent-to-add --verbose --force --dry-run --no-all --ignore-errors --renormalize").map(|_| ()),
            "commit" => with("aqvsnSo m: F: C: u? --all --quiet --verbose --signoff --message: --file: --amend --no-edit --no-verify --allow-empty --allow-empty-message --author: --date: --reuse-message: --fixup: --squash: --reset-author --dry-run --short --only --include --trailer: --cleanup: --no-gpg-sign --gpg-sign --no-post-rewrite --porcelain").map(|_| ()),
            "fetch" | "pull" => {
                let p = with("apPqvftnkru j: --all --prune --prune-tags --tags --no-tags --depth: --unshallow --quiet --verbose --force --dry-run --recurse-submodules? --no-recurse-submodules --jobs: --multiple --ff-only --ff --no-ff --rebase? --no-rebase --autostash --no-autostash --no-edit --no-commit --squash --stat --no-stat --progress --set-upstream --allow-unrelated-histories --deepen: --shallow-since:")?;
                if p.words.iter().skip(1).any(|w| w.starts_with('+') || w.contains(':')) { return ask("may overwrite branches"); }
                if remote(&p) { Ok(()) } else { elsewhere() }
            }
            "push" => {
                let p = with("uqvn --set-upstream --tags --follow-tags --quiet --verbose --dry-run --no-verify --porcelain --progress --no-progress --all --atomic --recurse-submodules? --no-recurse-submodules")?;
                if !remote(&p) { return ask("sends the project to an address that is not a known remote"); }
                if p.words.iter().skip(1).any(|w| w.starts_with(['+', ':'])) { ask("overwrites or deletes a branch on the other server") } else { Ok(()) }
            }
            "merge" => with("qvn m: F: --no-ff --ff-only --ff --squash --no-squash --no-commit --commit --no-edit --abort --continue --quit --stat --no-stat --message: --log? --quiet --verbose --no-verify --allow-unrelated-histories --signoff --autostash").map(|_| ()),
            "cherry-pick" | "revert" => with("nxs m: --abort --continue --skip --quit --no-commit --no-edit --mainline: --signoff --allow-empty --keep-redundant-commits").map(|_| ()),
            "rebase" => with("qvfn --onto: --abort --continue --skip --quit --autostash --no-autostash --rebase-merges? --root --keep-base --autosquash --no-autosquash --no-verify --quiet --verbose --stat --no-stat --committer-date-is-author-date --update-refs --force-rebase --empty: --signoff").map(|_| ()),
            "init" => {
                let p = with("q b: --quiet --initial-branch: --bare")?;
                if p.has(&["--bare"]) { state.linked.push("/".into()); }
                self.target(state, p.words.first().copied().unwrap_or("./x"), How::Create)
            }
            "mv" => with("vkn --verbose --dry-run")?.words.iter().try_for_each(|w| self.target(state, w, How::Change)),
            "gc" => with("q --quiet --auto").map(|_| ()),
            "notes" => if matches!(rest.first(), None | Some(&("list" | "show"))) { Ok(()) } else { ask("changes notes") },
            "clone" => {
                let p = with("qvnl b: o: j: --depth: --branch: --single-branch --no-single-branch --quiet --verbose --recurse-submodules? --recursive --shallow-submodules --no-tags --filter: --sparse --no-checkout --origin: --jobs: --no-recurse-submodules --shallow-since: --progress --no-hardlinks --remote-submodules")?;
                let Some(from) = p.words.first() else { return ask("the address is missing") };
                if from.contains("::") || from.starts_with('-') || from.contains("://") && !["https://", "http://", "ssh://", "git://"].iter().any(|s| from.starts_with(s)) { return elsewhere(); }
                let to = p.words.get(1).map_or_else(|| format!("./{}", basename(from.trim_end_matches('/')).trim_end_matches(".git").rsplit(':').next().unwrap_or("cloned")), |w| (*w).to_owned());
                self.target(state, &to, How::Create)?;
                self.brings_links(&to, state);
                Ok(())
            }
            "reset" => with("qN --soft --mixed --quiet --no-refresh").map(|_| ()),
            "clean" => if with("ndxXfq e: --dry-run --exclude: --quiet --force")?.has(&["n", "--dry-run"]) { Ok(()) } else { ask("deletes files that are not in Git") },
            "stash" => {
                let p = with("uaqkS m: --include-untracked --all --keep-index --no-keep-index --quiet --message: --staged --index --stat --patch --name-only")?;
                if matches!(p.words.first(), None | Some(&("push" | "list" | "show" | "pop" | "apply" | "save"))) { Ok(()) } else { ask("drops stashed work") }
            }
            "checkout" => {
                let p = with("qtlm b: --orphan: --track? --no-track --detach --quiet --progress --no-progress --guess --no-guess --recurse-submodules --no-recurse-submodules").map_err(|_| Doubt::plain("may discard local changes"))?;
                let new = p.has(&["b", "--orphan", "t", "--track"]);
                let file = p.words.first().is_some_and(|f| f.contains(['*', '?', '[', '$', '\u{1}']) || f.starts_with(['.', '/', ':']));
                if rest.contains(&"--") || !new && (p.words.len() > 1 || file) { return ask("may discard local changes"); }
                // A name can mean a branch or a file, and git then throws the changes of the file away.
                if let Some(name) = p.words.first().filter(|_| !new) { self.written.lock().unwrap_or_else(|e| e.into_inner()).extend(folders.iter().map(|f| (format!("{f}/{name}"), How::Absent))); }
                Ok(())
            }
            "switch" => with("qtd c: --create: --track? --no-track --detach --quiet --guess --no-guess --orphan: --progress --no-progress").map(|_| ()).map_err(|_| Doubt::plain("may discard local changes")),
            "restore" => if with("Sq s: --staged --source: --quiet").is_ok_and(|p| p.has(&["S", "--staged"])) { Ok(()) } else { ask("may discard local changes") },
            "rm" => if with("rqn --cached --dry-run --quiet --ignore-unmatch --recursive")?.has(&["--cached", "n", "--dry-run"]) { Ok(()) } else { ask("deletes files") },
            "branch" => with("arvqd u: --all --remotes --verbose --list? --show-current --merged? --no-merged? --contains? --no-contains? --sort: --format: --points-at: --set-upstream-to: --unset-upstream --track? --no-track --color? --no-color --column? --no-column --ignore-case --abbrev? --no-abbrev --delete --quiet").map(|_| ()).map_err(|_| Doubt::plain("replaces or deletes a branch")),
            "tag" => with("alsi n? m: F: --list? --annotate --message: --sort: --format: --points-at: --contains? --no-contains? --merged? --no-merged? --column? --file: --cleanup: --color? --ignore-case").map(|_| ()).map_err(|_| Doubt::plain("replaces or deletes a tag")),
            "remote" => if matches!(with("v --verbose --push --all --prune -n")?.words.first(), None | Some(&("show" | "get-url" | "update"))) { Ok(()) } else { ask("changes where the project is sent") },
            "reflog" => { let p = with(GIT_SHOW)?; if matches!(p.words.first(), Some(&("expire" | "delete" | "drop"))) { ask("deletes the history of branches") } else { Ok(()) } }
            "config" => {
                let p = with("lz --get --get-all --get-regexp --list --show-origin --show-scope --name-only --global --local --system --worktree --type: --bool --int --path --null --default: --includes --no-includes --all --show-names").map_err(|_| Doubt::plain("changes a setting of git that can start programs"))?;
                let words: &[&str] = &p.words;
                let look = p.has(&["--get", "--get-all", "--get-regexp", "--list", "l"]) && words.len() <= 2 || words.len() == 1 || matches!(words.first(), Some(&("list" | "get"))) && words.len() <= 2;
                let own = words.first().is_some_and(|k| ["user.name", "user.email", "pull.rebase", "pull.ff", "init.defaultbranch", "core.autocrlf", "push.default", "safe.directory", "push.autosetupremote", "rerere.enabled", "fetch.prune"].contains(&k.to_ascii_lowercase().as_str()));
                if look || own { Ok(()) } else { ask("changes a setting of git that can start programs") }
            }
            "worktree" => match rest { [] | ["list"] | ["list", "--porcelain"] => Ok(()), ["add", ..] => { let p = with("b: f-no --detach --quiet q")?; self.target(state, p.words.get(1).copied().unwrap_or("./tree"), How::Create) } _ => ask("changes worktrees") },
            "submodule" => if matches!(rest.first(), None | Some(&("status" | "init" | "update" | "summary" | "sync"))) && !rest.iter().any(|x| x.starts_with('-') && !matches!(*x, "--init" | "--recursive" | "--remote" | "--quiet" | "-q" | "--no-fetch") && !x.starts_with("--depth") && !x.starts_with("--jobs")) { Ok(()) } else { ask("changes submodules or runs a command in them") },
            "bisect" => if matches!(rest.first(), Some(&("start" | "good" | "bad" | "reset" | "skip" | "log" | "view" | "old" | "new"))) { Ok(()) } else { ask("runs a program for many versions") },
            "archive" => with("vl o: N --format: --output: --prefix: --list --verbose --worktree-attributes")?.all(&["o", "--output"]).into_iter().try_for_each(|w| self.target(state, w, How::Change)),
            _ => ask(format!("this use of git {} can change or discard work", short(sub))),
        }
    }

    fn containers(&self, name: &str, a: &[&str], segment: &Segment, state: &mut State, depth: usize) -> Check {
        let (compose, a) = if name.ends_with("-compose") { (true, a) } else if a.first() == Some(&"compose") { (true, &a[1..]) } else { (false, a) };
        let mut rest = a.to_vec();
        if compose {
            let p = self.take("compose", a, segment)?;
            rest = p.words;
            if rest.is_empty() { return Ok(()); }
            if forms::looks("compose", &rest) || matches!(rest.as_slice(), ["config", "--services" | "--quiet" | "-q" | "--images" | "--volumes"]) { return Ok(()); }
        }
        match rest.split_first() {
            Some((&"exec", args)) => {
                let p = self.take("exec", args, segment)?;
                let Some((_, inner)) = p.words.split_first().filter(|(_, inner)| !inner.is_empty()) else { return ask("Shibboleet cannot see what will run in the container") };
                for word in inner { self.frozen(word, segment, state)?; }
                if segment.piped_in && !state.feeds { return ask("Shibboleet cannot see what the program in the container gets"); }
                let line = quoted(inner);
                if segment.heredocs.is_empty() { self.elsewhere(&line, depth) } else { self.elsewhere_with(&line, segment, depth) }
            }
            Some((&"pull", args)) if !compose => self.take("docker-pull", args, segment).map(|_| ()),
            Some((&"pull", args)) if args.iter().all(|x| !x.starts_with('-') || *x == "-q" || *x == "--quiet") => Ok(()),
            _ => ask("starts, builds or changes containers"),
        }
    }

    fn cluster(&self, a: &[&str], segment: &Segment, state: &mut State, depth: usize) -> Check {
        let at = a.iter().position(|x| *x == "exec").unwrap_or(a.len());
        let own_settings = Spec::new("n: --namespace: --context: --cluster:").parse(&a[..at], false).is_ok_and(|(p, _)| p.words.is_empty());
        if at == a.len() || !own_settings {
            let diff = a.first() == Some(&"diff") && Spec::new("n: f: Rk --filename: --namespace: --context: --recursive --server-side").parse(&a[1..], false).is_ok_and(|(p, _)| p.words.is_empty());
            return if diff { Ok(()) } else if starts(a, &["port-forward", "proxy"]) { ask("opens a tunnel") } else { ask("changes the cluster or shows its secrets") };
        }
        let rest = &a[at + 1..];
        let Some(end) = rest.iter().position(|x| *x == "--").filter(|e| e + 1 < rest.len()) else { return ask("Shibboleet cannot see what will run in the pod") };
        let ok = Spec::new("itq n: c: --namespace: --container: --context: --cluster: --stdin? --tty? --quiet --request-timeout: --pod-running-timeout:").parse(&rest[..end], false).is_ok_and(|(p, _)| p.words.len() == 1);
        if !ok { return ask("Shibboleet does not know this use of kubectl exec"); }
        for word in &rest[end + 1..] { self.frozen(word, segment, state)?; }
        if segment.piped_in && !state.feeds { return ask("Shibboleet cannot see what the program in the pod gets"); }
        self.elsewhere_with(&quoted(&rest[end + 1..]), segment, depth)
    }

    pub(super) fn project(&self, name: &str, a: &[&str], state: &mut State) -> Check {
        if self.root { return ask(format!("{name} runs what the project says, here with root rights")); }
        // uv run pytest, bundle exec rspec
        if matches!((name, a.first().copied()), ("uv" | "poetry", Some("run")) | ("bundle", Some("exec"))) {
            return match a.get(1) { Some(tool) if PROJECT.contains(tool) => self.project(tool, &a[2..], state), _ => ask(format!("{name} can start any other program")) };
        }
        const ONLY_READ: &[&str] = &["shellcheck", "yamllint", "hadolint"];
        let looks = ONLY_READ.contains(&name) && reads(name, a) || matches!(a, ["--version" | "-version" | "--help" | "version"]) || matches!((name, a), ("npm", ["ls" | "list" | "outdated", ..]) | ("go", ["version"] | ["env"]) | ("composer", ["show" | "outdated", ..]) | ("cargo" | "rustc", ["-V" | "-vV"])) && !a.iter().any(|x| x.contains("config") || x.contains("prefix"));
        if looks { return Ok(()); }
        let elsewhere = values(a, &["-C", "-f", "--file", "--makefile", "--directory", "--prefix", "--manifest-path", "--project", "--cwd", "--rootdir", "--config", "-c", "-p"], true);
        // A compiler only reads what it gets, and -o is where the result goes.
        let compiles = matches!(name, "gcc" | "g++" | "cc" | "c++" | "clang" | "clang++" | "rustc" | "ld");
        let results = values(a, &["-o", "--out-dir", "--target-dir", "--output"], false);
        let a_all = a;
        let kept: Vec<&str> = a.iter().copied().filter(|x| !results.contains(x) && !results.iter().any(|r| x.ends_with(&format!("={r}")))).collect();
        let a = kept.as_slice();
        let mut folders = vec![".".to_owned()];
        folders.extend(elsewhere.iter().chain(positional(a, &[]).iter()).map(|x| (*x).to_owned()));
        let temporary = folders.iter().filter_map(|f| state.expand(f, self.home.as_deref())).flatten().filter_map(|f| self.full(state, &f)).flatten().any(|f| is_temporary(&f) || TEMPORARY.contains(&f.as_str()));
        let a = a_all;
        let places: Option<Vec<Vec<String>>> = folders.iter().map(|f| state.expand(f, self.home.as_deref()).and_then(|all| all.iter().map(|f| self.full(state, f)).collect::<Option<Vec<_>>>()).map(|all| all.concat())).collect();
        if let Some(code) = super::code_files::met(&self.code(), name, places.map(|all| all.concat()).as_deref(), &self.allowed) {
            return Err(Doubt { why: format!("{name} could run {}, which was written in this session, and {}", code.path, code.why), offer: Offer::Program(code.mark.clone()), script: None });
        }
        if !compiles && (temporary || kept.iter().any(|x| TEMPORARY.iter().any(|t| x.contains(&format!("{t}/"))))) { return ask(format!("{name} would run code from a temporary folder, where the agent can write what it likes")); }
        if !self.allowed.iter().any(|x| x == name) {
            return Err(Doubt { why: format!("{name} runs what the files of the project say"), offer: Offer::Program(name.to_owned()), script: None });
        }
        for word in a.iter().filter(|w| is_assignment(w)) {
            let (var, value) = word.split_once('=').unwrap_or_default();
            if steers_programs(var, value) && !only_for_projects(var) || value.contains([';', '|', '&', '`', '#', '$']) { return ask(format!("setting {var} can make another program run")); }
        }
        let words = positional(a, &["-C", "-f", "--directory", "--prefix", "--manifest-path", "-p", "--package"]);
        let first = words.first().copied().unwrap_or_default();
        let any = |list: &[&str]| words.iter().any(|w| list.contains(w));
        let leaves = match name {
            "make" | "gmake" | "ninja" | "rake" | "mvn" | "gradle" | "cmake" | "meson" | "./gradlew" | "./mvnw" => starts(a, &["--eval", "--install", "-e", "-E", "-P/"]) || words.iter().any(|x| ["install", "uninstall", "deploy", "publish", "release", "upload", "exec:", "db:drop", "db:reset", "db:purge", "devenv"].iter().any(|bad| x.contains(bad)) && !(matches!(name, "mvn" | "gradle" | "./gradlew" | "./mvnw") && *x == "install")),
            "cargo" => any(&["publish", "install", "uninstall", "login", "logout", "yank", "owner"]) || starts(a, &["--config", "--target-dir", "+"]),
            "go" => any(&["install"]) || first == "env" || starts(a, &["-exec", "-toolexec", "--exec", "--toolexec"]),
            "npm" | "pnpm" | "yarn" => words.iter().any(|w| w.starts_with("publ") || w.starts_with("unp")) || any(&["login", "logout", "adduser", "token", "exec", "x", "dlx", "create", "init", "config", "set", "owner", "access", "deprecate", "dist-tag", "link", "global", "cache", "explore"]) || starts(a, &["-g", "--global", "--location", "--registry"]),
            "composer" => ["global", "exec", "config", "create-project"].contains(&first),
            "uv" => !["sync", "lock", "tree", "venv", "add"].contains(&first),
            "poetry" => ["publish", "config", "run", "self", "cache"].contains(&first),
            "rails" => ["runner", "r", "console", "c", "dbconsole", "destroy", "credentials"].contains(&first) || words.iter().any(|x| ["db:drop", "db:reset", "db:purge"].iter().any(|b| x.contains(b))),
            "bundle" => ["config"].contains(&first),
            "dotnet" => ["nuget", "tool", "publish", "ef"].contains(&first),
            "mix" => words.iter().any(|x| x.contains("ecto.drop") || x.contains("hex.") || *x == "eval" || *x == "run" || *x == "cmd"),
            "sbt" => words.iter().any(|x| x.contains("eval")),
            "gcc" | "g++" | "cc" | "c++" | "clang" | "clang++" => starts(a, &["-wrapper", "-B", "-fplugin", "-specs", "@"]),
            "pylint" => starts(a, &["--init-hook", "--load-plugins"]),
            "pytest" | "tox" => starts(a, &["--basetemp", "exec", "-p"]),
            _ => false,
        };
        if leaves { return ask(format!("{name} reaches beyond the project")); }
        for target in values(a, &["-o"], compiles)
            .into_iter().chain(values(a, &["--output", "--out-dir", "--outdir", "--outDir", "--target-dir", "--prefix", "--output-file", "--install-dir", "-d", "-o"], false).into_iter().filter(|v| v.contains('/')))
        {
            self.target(state, target, How::Change)?;
        }
        Ok(())
    }
}

/// How often an awk program writes into a file. The strings are already taken out.
fn awk_writes(code: &str) -> usize {
    let mut found = 0;
    for (at, _) in code.match_indices("print") {
        if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') { continue; }
        let mut deep = 0usize;
        for c in code[at..].chars() {
            match c {
                '(' | '[' => deep += 1,
                ')' | ']' if deep == 0 => break,
                ')' | ']' => deep -= 1,
                ';' | '\n' | '}' if deep == 0 => break,
                '>' if deep == 0 => { found += 1; break; }
                _ => {}
            }
        }
    }
    found
}

/// Only the known ways to look at a MongoDB.
fn mongo_only_reads(text: &str) -> bool {
    const CALLS: &[&str] = &["find", "findOne", "count", "countDocuments", "estimatedDocumentCount", "distinct", "stats", "getCollection", "getCollectionNames", "getCollectionInfos", "getSiblingDB", "getName", "getIndexes", "serverStatus", "version", "hostInfo", "currentOp", "aggregate", "limit", "skip", "sort", "pretty", "toArray", "project", "explain", "size", "status", "isMaster", "hello", "printjson", "print", "ObjectId", "ISODate", "NumberLong", "listDatabases", "dataSize", "storageSize", "totalIndexSize", "totalSize", "isCapped", "tojson", "stringify", "itcount", "hint", "match"];
    if ["$out", "$merge", "$where", "$function", "$accumulator", "\\", "`"].iter().any(|b| text.contains(b)) { return false; }
    let mut code = String::new();
    let mut quote: Option<char> = None;
    for c in text.chars() { match quote { Some(q) if c == q => { quote = None; code.push('"'); } Some(_) => {} None if c == '"' || c == '\'' => { quote = Some(c); code.push('"'); } None => code.push(c) } }
    if quote.is_some() || code.contains("=>") || code.contains('=') || code.contains("](") || code.contains("](") || code.contains("//") || code.contains("/*") { return false; }
    let calls = code.match_indices('(').all(|(at, _)| {
        let name = code[..at].trim_end().rsplit(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').next().unwrap_or_default();
        CALLS.contains(&name)
    });
    calls && code.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()).all(|s| ["db.", "db[", "db ", "rs.status()", "rs.conf()", "sh.status()", "printjson(", "print(", "show ", "use ", "JSON.stringify(", "}", ")", "{", "]", "."].iter().any(|ok| s.starts_with(ok)) || s == "db") && !code.contains('[') || calls && !code.contains("db[") && !code.contains("][") && code.trim_start().starts_with("db.") && !code.contains(';')
}

/// Interpreters by their name without a version.
pub(super) fn interpreter(name: &str) -> Option<&str> {
    let bare = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    INTERPRETERS.contains(&name).then_some(name).or_else(|| INTERPRETERS.contains(&bare).then_some(bare)).map(|_| bare)
}
