//! Which commands of an agent run without a question.
//!
//! `command_risk` knows what is dangerous. That is not enough: whatever it does
//! not know would run. So a command also has to be ordinary: every program in it
//! is known to only look, or to work on the project it is started in, and every
//! file it writes lies where the agent may change files anyway: in a temporary
//! folder, or in a folder the person opened. The rule for files is the same as
//! for the file tools, so the shell is no way around them.
//!
//! This is no sandbox. `make` and `npm test` run what the project says.

use std::collections::{HashMap, HashSet};

use super::agent_files::grant_refusal;
use super::command_risk::{
    basename, code_risk, is_assignment, is_login_file, is_system_path, lex, normalized, opens_for_writing, under, unwrap_wrappers, Segment, ARGV_WRAPPERS, CALL, PROCSUBST, SHELLS, SQL_CLIENTS, SUBST, SYSTEM_PATHS, WATCH,
};
use super::forms::{self, Spec};
use super::programs::interpreter;
use super::read_only::reads;
use super::shell_words::Lexed;

/// Where a command would run and what is allowed there.
#[derive(Debug, Clone, Default)]
pub(super) struct Place {
    /// The folder of the shell; more than one if Shibboleet has two opinions. An
    /// empty list is a new shell, which starts in the home folder.
    pub cwd: Vec<String>,
    /// The shell may have gone somewhere else since.
    pub lost: bool,
    pub home: Option<String>,
    /// The login itself is root.
    pub root: bool,
    /// Folders the person opened for changes.
    pub folders: Vec<String>,
    /// Programs the person allowed, by name, and scripts, by [`script_mark`].
    pub allowed: Vec<String>,
    /// Scripts Shibboleet has just read, as they are written in the command.
    pub looked_into: Vec<String>,
    /// What the command would write, collected while it is judged: a link on the way
    /// can lead out of the folders that are allowed, which only the server can tell.
    pub written: std::sync::Arc<std::sync::Mutex<Vec<(String, How)>>>,
    /// Files that code would load, collected in the same way.
    pub loaded: std::sync::Arc<std::sync::Mutex<Vec<Loaded>>>,
    /// Code that commands of this session wrote into files and that needs a decision before a
    /// tool of the project runs it. What the judged command writes is added.
    pub code: std::sync::Arc<std::sync::Mutex<Vec<super::code_files::Code>>>,
    /// The terminal is on another computer than the session, so nothing the person
    /// opened or allowed applies there.
    pub foreign: Option<String>,
}

/// What only a look at the server can tell about code that loads other files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Loaded {
    /// Python looks for these modules in this folder first.
    Modules { folder: String, names: Vec<String> },
    /// This has to be an ordinary file; in its place could be code.
    Data(String),
}

impl Place {
    /// What the last judged command would write.
    pub fn take_written(&self) -> Vec<(String, How)> { std::mem::take(&mut *self.written.lock().unwrap_or_else(|e| e.into_inner())) }

    pub fn take_loaded(&self) -> Vec<Loaded> { std::mem::take(&mut *self.loaded.lock().unwrap_or_else(|e| e.into_inner())) }

    pub(super) fn load(&self, what: Loaded) {
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if !loaded.contains(&what) { loaded.push(what); }
    }

    pub fn code(&self) -> Vec<super::code_files::Code> { self.code.lock().unwrap_or_else(|e| e.into_inner()).clone() }

    /// What code of this language loads that lies in `folder`.
    pub fn loads_from(&self, language: &str, code: &str, folder: &str) {
        let names = if language == "python" { super::loaded_code::python_modules(code) } else { Vec::new() };
        if !names.iter().all(|m| super::loaded_code::built_in(m)) { self.load(Loaded::Modules { folder: folder.to_owned(), names }); }
        for file in super::loaded_code::data_files(language, code) { self.load(Loaded::Data(normalized(&format!("{folder}/{file}")))); }
    }

    /// The same file under its real path, after links are followed.
    pub fn leads_to(&self, path: &str, how: How) -> Option<Doubt> {
        let found = self.file(path, how).err();
        self.take_written();
        found
    }
}

/// What the person could allow for the rest of the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Offer {
    Nothing,
    Folder(String),
    Program(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Doubt {
    pub why: String,
    pub offer: Offer,
    /// A script that has to be read first: as written, and its full path.
    pub script: Option<Box<Script>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Script {
    pub word: String,
    pub path: String,
    /// The program that runs it; empty if the file says it itself.
    pub runner: String,
    /// The folder in which it runs. `None`: the command went somewhere Shibboleet cannot work out.
    pub cwd: Option<Vec<String>>,
}

impl Script {
    /// What the script has in place of the place of the command.
    pub fn place(&self, place: &Place) -> Place { Place { cwd: self.cwd.clone().unwrap_or_default(), lost: self.cwd.is_none(), ..place.clone() } }
}

pub(super) type Check = Result<(), Doubt>;

impl Doubt {
    pub fn plain(why: impl Into<String>) -> Self { Self { why: why.into(), offer: Offer::Nothing, script: None } }
}

pub(super) fn ask<T>(why: impl Into<String>) -> Result<T, Doubt> {
    Err(Doubt { why: why.into(), offer: Offer::Nothing, script: None })
}

/// The name under which a script with exactly this content is allowed.
pub(super) fn script_mark(content: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("script:{}", hex::encode(Sha256::digest(content)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum How {
    /// Makes something new and never touches what is there.
    Create,
    Change,
    Delete,
    Permissions,
    /// Nothing is written, but the file must not exist: a program would take its orders from it.
    Absent,
    /// A folder in which git works. Its settings and hooks have to be looked at.
    Project,
    ProjectWork,
}

impl How {
    pub fn writes(self) -> bool { !matches!(self, Self::Absent | Self::Project | Self::ProjectWork) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Computed {
    #[default]
    Unknown,
    /// Only a date or a name.
    Tame,
    Number,
    Temporary,
    /// The current folder.
    Here,
}

#[derive(Clone, Default)]
pub(super) struct State {
    /// `None`: the command went to a folder Shibboleet cannot work out.
    pub cwd: Option<Vec<String>>,
    /// Where the shell still is if the last cd failed.
    pub fallback: Option<Option<Vec<String>>>,
    pub vars: HashMap<String, Vec<String>>,
    /// Variables that got a value nobody can see.
    pub unknown: HashSet<String>,
    pub functions: HashSet<String>,
    pub computed: Computed,
    /// Something before this point may have changed files.
    pub acted: bool,
    /// Something before this point certainly names a file it writes.
    pub wrote: bool,
    /// Folders into which something before this point may have brought links.
    pub linked: Vec<String>,
    /// Folders into which something before this point may have brought whole Git projects.
    pub brought: Vec<String>,
    /// set -e: a cd that fails ends everything.
    pub strict: bool,
    /// Values add up instead of replacing each other, because the order is not certain.
    pub mixed: bool,
    /// The words of this part into which the shell puts values.
    pub live: Vec<String>,
    /// What this part reads comes from echo or printf, as written in the command.
    pub feeds: bool,
    /// What this part prints ends up in a file.
    pub kept: bool,
}

/// A variable gets a value nobody has seen.
pub(super) fn bind(state: &mut State, name: &str) -> Check {
    if name.contains(['$', '`']) || name.contains(SUBST) { return ask("Shibboleet cannot tell which variable is set"); }
    let name = name.split(['[', '+']).next().unwrap_or(name);
    if steers_programs(name, "\u{0}") { return ask(format!("setting {name} can make another program run")); }
    state.assign(name, None, false);
    Ok(())
}

fn is_terminal_device(word: &str) -> bool {
    let word = word.rsplit('=').next().unwrap_or(word);
    let path = normalized(word);
    path.starts_with("/dev/pts") || path.starts_with("/dev/tty") || path.starts_with("/dev/vcs") || path == "/dev/console" || path == "/dev/ptmx"
        || path.strip_prefix("/proc/").and_then(|p| p.split_once('/')).is_some_and(|(process, rest)| {
            let inside = rest.split('/').any(|part| matches!(part, "fd" | "mem" | "environ" | "root" | "cwd" | "map_files" | "pagemap") || has_glob(part));
            inside && (process.contains(|c: char| c.is_ascii_digit() || c == '$' || c == '\u{1}') || matches!(process, "self" | "thread-self") || has_glob(process))
        })
}

pub(super) fn is_temporary(path: &str) -> bool { TEMPORARY.iter().any(|t| path.len() > t.len() + 1 && under(path, &[t])) }

pub(super) const TEMPORARY: &[&str] = &["/tmp", "/var/tmp", "/dev/shm"];
const MORE_SYSTEM: &[&str] = &["/run", "/var/run", "/var/backups", "/var/mail", "/var/spool", "/var/cache", "/proc", "/sys", "/dev", "/snap", "/nix"];
const PROGRAM_FOLDERS: &[&str] = &["/bin", "/usr/bin", "/sbin", "/usr/sbin", "/usr/local/bin", "/usr/local/sbin", "/snap/bin"];
const MOST: usize = 64;

/// Tools that build and test a project. They run what the project says.
pub(super) const PROJECT: &[&str] = &[
    "make", "gmake", "ninja", "cmake", "ctest", "meson", "cargo", "rustc", "rustfmt", "clippy-driver", "go", "gofmt", "gcc", "g++", "cc", "c++", "clang", "clang++", "ld", "ar", "mvn", "gradle",
    "java", "javac", "pytest", "tox", "eslint", "tsc", "jest", "vitest", "vite", "webpack", "prettier", "black", "ruff", "mypy", "flake8", "pylint", "isort", "phpunit", "composer", "bundle",
    "rake", "rails", "rspec", "rubocop", "dotnet", "swift", "npm", "pnpm", "yarn", "poetry", "uv", "mix", "sbt", "shellcheck", "yamllint", "hadolint", "ansible-lint",
];

/// Shell variables that another program or the shell itself takes as an order.
pub(super) fn steers_programs(name: &str, value: &str) -> bool {
    // PATH+=:/tmp, BASH_ALIASES[ls]=…
    let name = name.split(['+', '[']).next().unwrap_or(name);
    match name {
        "PATH" => value.is_empty() || value.split(':').any(|part| {
            let own = ["$PATH", "${PATH}"].contains(&part) || ["$HOME/", "${HOME}/", "~/"].iter().any(|h| part.starts_with(h));
            let fixed = part.starts_with('/') && !under(&normalized(part), TEMPORARY);
            !own && !fixed || part.contains("..")
        }),
        "NODE_OPTIONS" => !value.split_whitespace().all(|w| ["--max-old-space-size=", "--max-semi-space-size=", "--no-warnings", "--trace-warnings", "--trace-deprecation", "--no-deprecation", "--dns-result-order=", "--openssl-legacy-provider", "--stack-trace-limit="].iter().any(|ok| w.starts_with(ok))),
        "PAGER" | "GIT_PAGER" | "SYSTEMD_PAGER" | "MANPAGER" | "AWS_PAGER" | "BAT_PAGER" | "PSQL_PAGER" | "DPKG_PAGER" | "GH_PAGER" | "DELTA_PAGER" => !matches!(value, "" | "cat" | "less"),
        "EDITOR" | "VISUAL" | "GIT_EDITOR" | "GIT_SEQUENCE_EDITOR" | "SYSTEMD_EDITOR" | "KUBE_EDITOR" => !matches!(value, "true" | ":" | "nano" | "vi" | "vim"),
        "SYSTEMD_LESS" => !value.chars().all(|c| c.is_ascii_alphabetic()),
        "PGPASSWORD" | "PGHOST" | "PGPORT" | "PGUSER" | "PGDATABASE" | "PGCONNECT_TIMEOUT" | "PGTZ" | "PGAPPNAME" | "PGDATA" | "PGCLIENTENCODING" | "MYSQL_PWD" | "MYSQL_HOST" | "MYSQL_USER" | "MYSQL_DATABASE" | "MYSQL_PASSWORD" | "MYSQL_ROOT_PASSWORD" => false,
        "SCREENRC" | "TAPE" | "TMUX_TMPDIR" => true,
        "SYSTEMD_COLORS" | "GIT_TERMINAL_PROMPT" | "GIT_TRACE" | "GIT_AUTHOR_NAME" | "GIT_AUTHOR_EMAIL" | "GIT_AUTHOR_DATE" | "GIT_COMMITTER_NAME" | "GIT_COMMITTER_EMAIL" | "GIT_COMMITTER_DATE" | "GIT_OPTIONAL_LOCKS" | "GIT_MERGE_AUTOEDIT" => false,
        "PIP_DISABLE_PIP_VERSION_CHECK" | "PIP_NO_CACHE_DIR" | "PIP_NO_INPUT" | "npm_config_loglevel" | "npm_config_yes" | "npm_config_fund" | "npm_config_audit" | "CARGO_TERM_COLOR" | "CARGO_INCREMENTAL" | "PYTEST_ADDOPTS_NONE" => false,
        "ENV" | "PS0" | "PS1" | "PS2" | "PS4" | "SHELLOPTS" | "BASHOPTS" | "IFS" | "SHELL" | "HOME" | "HISTFILE" | "INPUTRC" | "CDPATH" | "PWD" | "OLDPWD" | "FPATH" | "ZDOTDIR" | "TMPDIR" | "TMP" | "TEMP" | "LESS" | "MORE" | "BROWSER" | "MANOPT"
        | "PERL5DB" | "PHPRC" | "PSQLRC" | "WGETRC" | "CURL_HOME" | "SSLKEYLOGFILE" | "OPENSSL_MODULES" | "OPENSSL_ENGINES" | "KUBECONFIG" | "GNUPGHOME" | "VIMINIT" | "EXINIT" | "ZIPOPT" | "UNZIP" | "GZIP" | "RUSTC" | "CC" | "CXX" | "LD" | "AR" | "CPP" | "MAKEFILES" | "MAKEFLAGS" | "GNUMAKEFLAGS"
        | "PROMPT_COMMAND" | "PROMPT_DIRTRIM" | "TERMINFO" | "TERMCAP" | "MTR_PACKET" | "LOCPATH" | "NLSPATH" | "HOSTALIASES" | "RESOLV_HOST_CONF" | "PATHEXT" | "POSIXLY_CORRECT" | "GLOBIGNORE" | "EXECIGNORE" | "FCEDIT" | "FIGNORE" | "NULLCMD" | "READNULLCMD" | "SSH_AUTH_SOCK" => true,
        name => {
            let upper = name.to_ascii_uppercase();
            const STARTS: &[&str] = &["LD_", "DYLD_", "GIT_", "BASH_", "LESS", "PERL", "RUBY", "PYTHON", "NODE_PATH", "GEM_", "BUNDLE_", "PIP_", "NPM_CONFIG_", "CARGO_", "JAVA_TOOL", "_JAVA", "JDK_JAVA", "MAVEN_", "GRADLE_", "SBT_", "ANSIBLE_", "HELM_", "TF_", "TERRAFORM_", "RESTIC_", "BORG_", "RCLONE_", "RSYNC_", "CVS_", "SVN_", "HG", "DOCKER_", "BUILDKIT_", "COMPOSE_", "CONTAINER", "DBUS_", "SYSTEMD_", "APT_", "DPKG_", "RPM_", "MAN", "GCONV_", "GLIBC_", "MALLOC_", "TAR_", "BAT_", "FZF_", "RIPGREP_", "ACK", "AG_", "AWK", "GAWK", "PYTEST_", "COREPACK_", "YARN_", "PNPM_", "DENO_", "BUN_", "LUA_", "TCL", "R_", "JUPYTER_", "KUBE", "PG", "MYSQL_", "MARIADB_", "SQLITE_", "PHP_", "VAGRANT_", "AWS_", "GOOGLE_", "CLOUDSDK_", "AZURE_"];
            const HARMLESS: &[&str] = &["PYTHONUNBUFFERED", "PYTHONDONTWRITEBYTECODE", "PYTHONIOENCODING", "PYTHONUTF8", "PYTHONWARNINGS", "PYTHONHASHSEED", "MANWIDTH", "MANROFFSEQ", "AWS_REGION", "AWS_DEFAULT_REGION", "AWS_PROFILE", "AWS_DEFAULT_OUTPUT", "DOCKER_BUILDKIT", "COMPOSE_PROJECT_NAME", "CONTAINER", "CONTAINER_NAME", "MANIFEST"];
            const ENDS: &[&str] = &["_COMMAND", "_CMD", "_PAGER", "_EDITOR", "_OPTS", "_OPTIONS", "_ARGS", "_FLAGS", "FLAGS", "_PROG", "_PROGRAM", "_CONFIG", "_CONF", "_CONFIG_FILE", "_CONFIG_PATH", "_CONFIG_HOME", "_RC", "RC_FILE", "_PRELOAD", "_SHELL", "_PROXY", "_ASKPASS", "_PLUGIN", "_PLUGINS", "_PLUGIN_PATH", "_LOADER", "_WRAPPER", "_HOOK", "_HOOKS", "_LIBRARY_PATH", "_EXEC", "_RSH", "_SSH", "_PATH_INFO"];
            !HARMLESS.contains(&name) && (STARTS.iter().any(|s| upper.starts_with(s)) || ENDS.iter().any(|s| upper.ends_with(s)))
        }
    }
}

/// These only reach what the tools of a project do, and the person allowed those.
pub(super) fn only_for_projects(name: &str) -> bool {
    ["RUSTFLAGS", "CARGO_", "GOFLAGS", "CFLAGS", "CXXFLAGS", "CPPFLAGS", "LDFLAGS", "PYTEST_", "MAVEN_OPTS", "GRADLE_OPTS", "JAVA_OPTS", "npm_config_", "RUST_"].iter().any(|s| name.starts_with(s)) && !["CARGO_HOME", "RUSTC_WRAPPER"].contains(&name) && !name.ends_with("_RUNNER") && !name.ends_with("_LINKER")
}

/// Why the command has to wait for the person, if it has.
pub(super) fn doubt(command: &str, place: &Place) -> Option<Doubt> {
    place.take_written();
    let mut state = State { cwd: (!place.lost).then(|| place.cwd.clone()), ..State::default() };
    if let Err(doubt) = place.walk(command, &mut state, 0) { return Some(doubt); }
    let changes = place.written.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(_, how)| how.writes());
    // One command alone opens its files at once.
    if changes && lex(command).is_ok_and(|l| l.background && l.segments.iter().filter(|s| s.words.first().is_none_or(|w| w != "cd")).count() > 1) { return Some(Doubt::plain("a part of it goes on in the background and can change files after they were checked")); }
    None
}

/// The language of a script: what the command says, or its first line.
pub(super) fn runner_of(content: &str, runner: &str) -> String {
    let first = content.lines().next().unwrap_or_default();
    let named = first.strip_prefix("#!").map(|line| {
        let mut words = line.split_whitespace().map(basename).filter(|w| *w != "env" && !w.starts_with('-'));
        words.next().unwrap_or_default().to_owned()
    });
    if runner.is_empty() { named.unwrap_or_else(|| "sh".into()) } else { runner.to_owned() }
}

/// The same for the content of a script that `runner` runs.
pub(super) fn doubt_in_script(content: &str, runner: &str, place: &Place) -> Option<Doubt> {
    let runner = runner_of(content, runner);
    if SHELLS.contains(&runner.as_str()) || matches!(runner.as_str(), "source" | ".") {
        return match super::command_risk::classify_for_agent(content) {
            super::command_risk::Risk::Dangerous(why) => Some(Doubt::plain(why)),
            super::command_risk::Risk::Safe => doubt(content, place),
        };
    }
    match interpreter(&runner) {
        Some(language) => code_risk(content).or_else(|| strange_code(language, content)).map(|why| Doubt { why, offer: Offer::Nothing, script: None }),
        None => Some(Doubt { why: format!("Shibboleet does not know {runner}"), offer: Offer::Nothing, script: None }),
    }
}

/// Whether what the first of these parts prints is written into a file, by itself or further down the pipe.
fn goes_into_a_file(parts: &[Segment]) -> bool {
    let pipe = parts.iter().skip(1).take_while(|s| s.piped_in).count();
    parts.iter().take(pipe + 1).enumerate().any(|(at, s)| {
        s.redirects.iter().any(|(op, to)| op != "<" && !to.starts_with("/dev/") && !to.starts_with('&')) || at > 0 && s.words.iter().any(|w| matches!(basename(w), "tee" | "sponge" | "dd"))
    })
}

/// Nothing a shell could mistake for a program, if the question is already over.
pub(super) fn is_plain_answer(line: &str) -> bool {
    let line = line.trim();
    matches!(line.to_ascii_lowercase().as_str(), "" | "y" | "n" | "yes" | "no" | "q" | "a" | "c" | "quit" | "exit" | "ok" | "abort" | "cancel" | "skip" | "retry") || line.len() <= 6 && line.chars().all(|c| c.is_ascii_digit())
}

/// An answer to a question of a program: one plain word, or leaving an editor.
pub(super) fn is_short_answer(line: &str) -> bool {
    let line = line.trim();
    matches!(line, ":q" | ":q!" | ":wq" | ":x") || line.chars().count() <= 64 && line.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | '@'))
}

pub(super) fn has_glob(text: &str) -> bool { text.contains(['*', '?', '[']) }

pub(super) fn short(text: &str) -> String {
    let clean: String = text.replace(SUBST, "$(…)").replace(PROCSUBST, "<(…)").chars().take(80).collect();
    clean
}

pub(super) fn strings(args: &[String]) -> Vec<&str> { args.iter().map(String::as_str).collect() }

pub(super) fn positional<'a>(args: &[&'a str], with_value: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let (mut skip, mut only) = (false, false);
    for a in args {
        if std::mem::take(&mut skip) { continue; }
        if only || !a.starts_with('-') || *a == "-" { out.push(*a); }
        else if *a == "--" { only = true; }
        else if with_value.contains(a) { skip = true; }
    }
    out
}

/// The values of an option: -o X, -oX (`glued`), --out X, --out=X.
pub(super) fn values<'a>(args: &[&'a str], names: &[&str], glued: bool) -> Vec<&'a str> {
    let mut out = Vec::new();
    for (i, a) in args.iter().enumerate() {
        for name in names {
            if a == name { out.extend(args.get(i + 1)); }
            else if let Some(rest) = a.strip_prefix(name) {
                if let Some(value) = rest.strip_prefix('=') { out.push(value); }
                else if glued && !name.starts_with("--") { out.push(rest); }
            }
        }
    }
    out
}

/// Calls that only compute or show something. Every other call makes the code wait.
const CALLS_PYTHON: &str = "parse print len range str int float bool list dict set tuple frozenset sorted reversed enumerate zip map filter sum min max abs round any all isinstance issubclass type repr ord chr hex oct bin bytes bytearray format iter next hash id divmod pow super property object open exit quit read readline readlines splitlines split rsplit strip lstrip rstrip join replace startswith endswith lower upper title capitalize find rfind index count encode decode append extend insert pop clear update add discard sort reverse copy keys values items get setdefault fromkeys load loads dump dumps safe_load safe_load_all safe_dump group groups groupdict match search fullmatch findall finditer sub now today utcnow strftime strptime isoformat fromisoformat fromtimestamp timestamp timedelta date datetime time sleep Counter defaultdict OrderedDict namedtuple most_common deque popleft appendleft chain product combinations permutations islice groupby partial reduce md5 sha1 sha256 sha512 hexdigest digest b64encode b64decode urlsafe_b64decode urlsafe_b64encode unquote quote urlparse urlsplit parse_qs parse_qsl urlencode exists isfile isdir islink getsize getmtime basename dirname abspath realpath expanduser normpath splitext relpath listdir scandir walk stat getcwd getpid getenv cpu_count uname getloadavg getuid glob rglob iglob Path read_text read_bytes iterdir resolve is_file is_dir is_symlink relative_to with_suffix with_name platform machine python_version release version processor node reader DictReader writer DictWriter writerow writerows writeheader write flush mean median mode stdev pstdev variance floor ceil sqrt log log10 log2 exp gcd isnan isclose ip_address ip_network ip_interface hosts UUID uuid4 uuid5 Decimal Fraction quantize ArgumentParser add_argument parse_args add_parser add_subparsers print_help pprint pformat indent dedent wrap fill shorten ljust rjust center zfill isdigit isalpha isalnum isspace isnumeric isidentifier isupper islower partition rpartition translate maketrans casefold swapcase expandtabs total_seconds weekday isocalendar choice randint random shuffle sample uniform seed token_hex token_urlsafe unpack pack calcsize decompress compress ValueError Exception KeyError TypeError RuntimeError IndexError SystemExit FileNotFoundError itemgetter getLogger info warning error debug exception critical field dataclass asdict astuple Enum auto read_string sections options getint getboolean getfloat has_option has_section to_bytes from_bytes bit_length lru_cache cache wraps deepcopy escape unescape monthrange asctime localtime gmtime mktime perf_counter monotonic ctime category normalize name accumulate starmap repeat cycle zip_longest union intersection difference issubset issuperset";
const CALLS_NODE: &str = "log error warn info table dir stringify parse require readFileSync existsSync statSync lstatSync readdirSync realpathSync accessSync keys values entries assign fromEntries freeze map filter reduce join split forEach slice splice sort reverse concat includes indexOf lastIndexOf find findIndex some every flat flatMap push pop shift unshift trim trimStart trimEnd toString toFixed toUpperCase toLowerCase replace replaceAll match matchAll test startsWith endsWith padStart padEnd repeat charAt charCodeAt codePointAt fromCharCode substring substr Date now getTime toISOString toLocaleString toLocaleDateString getFullYear getMonth getDate Number String Boolean Array Object isArray from of parseInt parseFloat isNaN isInteger isFinite max min floor ceil round abs random sqrt pow Map Set has get set add delete uptime memoryUsage cwd hrtime resolve basename dirname extname relative normalize URL URLSearchParams encodeURIComponent decodeURIComponent encodeURI decodeURI Error exit isFile isDirectory localeCompare write alloc byteLength";
const CALLS_PHP: &str = "phpversion phpinfo ini_get ini_get_all extension_loaded get_loaded_extensions function_exists class_exists defined constant json_encode json_decode json_last_error json_last_error_msg var_dump var_export print_r printf sprintf print echo date gmdate time microtime strtotime mktime strlen mb_strlen count sizeof implode explode join in_array array_keys array_values array_filter array_merge array_unique array_slice array_sum array_column array_search array_key_exists array_reverse array_combine array_flip array_diff sort rsort ksort asort range min max round floor ceil abs intval floatval strval boolval is_array is_string is_numeric is_null isset empty strtolower strtoupper ucfirst ucwords trim ltrim rtrim str_replace str_repeat str_pad str_contains str_starts_with str_ends_with substr strpos stripos strrev strcmp nl2br htmlspecialchars number_format preg_match preg_match_all preg_quote preg_split php_ini_loaded_file php_ini_scanned_files php_uname php_sapi_name sys_get_temp_dir memory_get_usage memory_get_peak_usage memory_limit get_cfg_var getmypid gethostname sys_getloadavg disk_free_space disk_total_space file_exists is_file is_dir is_readable is_writable filesize filemtime file_get_contents file scandir glob basename dirname realpath pathinfo filter_var password_hash password_verify md5 sha1 hash hash_algos base64_encode base64_decode bin2hex hex2bin urlencode urldecode rawurlencode parse_url parse_str http_build_query random_int rand mt_rand uniqid serialize timezone_identifiers_list date_default_timezone_get opcache_get_status opcache_get_configuration usleep sleep exit die DateTime DateTimeZone format getTimestamp array list";

/// The code without comments and strings. Strings that can hold code of their own stay,
/// and one with escapes has a ? in it, because it says something else than it shows.
pub(super) fn bare_code(language: &str, code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let comment = c == '#' && language != "node" || c == '/' && chars.get(i + 1) == Some(&'/') && matches!(language, "node" | "php") && !out.ends_with([':', '(', ',', '=']);
        if comment { while i < chars.len() && chars[i] != '\n' { i += 1; } continue; }
        if !matches!(c, '\'' | '"' | '`') { out.push(c); i += 1; continue; }
        let long = language == "python" && chars.get(i + 1) == Some(&c) && chars.get(i + 2) == Some(&c);
        let before: String = out.chars().rev().take_while(|c| c.is_ascii_alphabetic()).collect();
        let keeps = language == "python" && before.len() <= 2 && before.to_ascii_lowercase().contains('f') || language == "node" && c == '`' || language == "php" && c == '"';
        i += if long { 3 } else { 1 };
        out.push(' ');
        out.push('"');
        let mut escapes = false;
        while i < chars.len() {
            if chars[i] == '\\' { escapes = true; i += 2; continue; }
            if chars[i] == c && (!long || chars.get(i + 1) == Some(&c) && chars.get(i + 2) == Some(&c)) { break; }
            if keeps { out.push(chars[i]); }
            i += 1;
        }
        i += if long { 3 } else { 1 };
        if escapes { out.push('?'); }
        out.push_str(if keeps { " \"" } else { "\"" });
    }
    out
}

/// A call Shibboleet does not know, in a language where it can recognise calls.
fn unknown_call(language: &str, code: &str) -> Option<String> {
    let known = match language { "python" => CALLS_PYTHON, "node" | "nodejs" => CALLS_NODE, "php" => CALLS_PHP, _ => return None };
    let language = if language == "nodejs" { "node" } else { language };
    let bare = bare_code(language, code);
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    // Names the code itself gives to its functions.
    let words: Vec<&str> = bare.split(|c: char| !ident(c)).filter(|w| !w.is_empty()).collect();
    let mut own: Vec<&str> = words.windows(2).filter(|w| matches!(w[0], "def" | "class" | "function")).map(|w| w[1]).collect();
    if language == "node" {
        for (at, _) in bare.match_indices("=>") {
            let start = bare[..at].rfind([';', '\n']).map_or(0, |i| i + 1);
            let mut names = bare[start..at].trim_start().split(|c: char| !ident(c)).filter(|w| !w.is_empty());
            if names.next().is_some_and(|w| matches!(w, "const" | "let" | "var")) { own.extend(names.next()); }
        }
    }
    const KEYWORDS: &[&str] = &["if", "elif", "else", "for", "while", "in", "and", "or", "not", "return", "with", "as", "is", "lambda", "yield", "raise", "except", "await", "async", "switch", "catch", "function", "typeof", "new", "of", "case", "foreach", "elseif", "fn", "use", "throw", "assert", "del", "from", "import", "print", "echo", "do", "instanceof", "match", "array", "list", "isset", "empty"];
    for (at, _) in bare.match_indices('(') {
        let before = bare[..at].trim_end();
        if before.ends_with([']', ')', '}', '"']) && !(before.ends_with(')') && language == "python" && bare[..at].ends_with('\n')) {
            // f()(), a["x"](), "x"(): what is called there is only known when it runs.
            if before.ends_with('}') || bare[before.len()..at].contains('\n') { continue; }
            return Some("the code calls something Shibboleet cannot see".into());
        }
        let name: &str = &before[before.char_indices().rev().take_while(|(_, c)| ident(*c)).last().map_or(before.len(), |(i, _)| i)..];
        if name.is_empty() { continue; }
        let head = &before[..before.len() - name.len()];
        if language == "php" && head.ends_with('$') { return Some("the code calls something Shibboleet cannot see".into()); }
        if KEYWORDS.contains(&name) || own.contains(&name) && !head.ends_with('.') || own.contains(&name) && head.ends_with("self.") || known.split(' ').any(|k| k == name) { continue; }
        return Some(format!("the code calls {name}(), and Shibboleet does not know what that does"));
    }
    // Parts of a module can also be handed over without a call.
    let parts = |module: &str, fine: &[&str]| -> Option<String> {
        bare.match_indices(module).find_map(|(at, _)| {
            if bare[..at].ends_with(|c: char| ident(c) || c == '.') { return None; }
            let rest = bare[at + module.len()..].strip_prefix('.')?;
            let name = &rest[..rest.find(|c: char| !ident(c)).unwrap_or(rest.len())];
            (!fine.contains(&name)).then(|| format!("the code uses {module}.{name}, and Shibboleet cannot follow it"))
        })
    };
    match language {
        "python" => {
            if bare.lines().any(|l| l.trim_start().starts_with("from os import") && !l.contains("import path")) { return Some("the code uses parts of os under other names".into()); }
            if words.windows(3).any(|w| w[0] == "import" && w[1] == "os" && w[2] == "as") { return Some("the code uses parts of os under other names".into()); }
            parts("os", &["path", "listdir", "environ", "getenv", "getcwd", "sep", "linesep", "walk", "scandir", "stat", "lstat", "cpu_count", "getpid", "getppid", "name", "uname", "getloadavg", "access", "getuid", "geteuid", "getgid", "R_OK", "W_OK", "X_OK", "F_OK", "readlink", "statvfs", "devnull", "pathsep"])
                .or_else(|| parts("sys", &["argv", "stdin", "stdout", "stderr", "exit", "version", "version_info", "path", "platform", "executable", "maxsize", "prefix", "byteorder", "getsizeof", "getdefaultencoding", "implementation", "base_prefix"]))
        }
        "node" => parts("process", &["argv", "env", "version", "versions", "platform", "arch", "cwd", "uptime", "memoryUsage", "exit", "stdout", "stderr", "pid", "hrtime", "exitCode", "release", "title", "features", "config"])
            .or_else(|| bare.contains("fs[").then(|| "the code calls something Shibboleet cannot see".into())),
        _ => None,
    }
}

/// Things a program in another language could do without `command_risk` noticing.
pub(super) fn strange_code(language: &str, code: &str) -> Option<String> {
    const WORDS: &[&str] = &[
        "__import__", "__dict__", "__class__", "__subclasses__", "__globals__", "__builtins__", "__getattribute__", "getattr", "setattr", "delattr", "globals", "locals", "vars", "builtins", "compile", "importlib",
        "ctypes", "syscall", "socket", "process.binding", "mainmodule", "globalthis", "constructor", "public_send", "const_get", "instance_variable_get", "define_method", "file_put_contents", "fwrite", "fopen",
        "mail", "assert", "call_user_func", "create_function", "symlink", "link", "mkdir", "touch", "setuid", "putenv", "sock", "http", "fetch", "net", "copyfile", "rename", "move_uploaded_file", "dl",
        "sysopen", "opendir", "syswrite", "input", "breakpoint", "startfile", "replace(target", "hardlink_to", "symlink_to",
    ];
    if opens_for_writing(code) { return Some("the code writes files".into()); }
    let sets = code.match_indices("environ[").any(|(at, _)| code[at..].split_once(']').is_none_or(|(_, rest)| { let rest = rest.trim_start(); rest.starts_with(['+', '|']) || rest.starts_with('=') && !rest.starts_with("==") }));
    if sets { return Some("the code changes a setting that other programs follow".into()); }
    if let Some(why) = super::hidden_code::reads_otherwise(language, code) { return Some(why); }
    let lower = code.to_ascii_lowercase();
    let has = |word: &str| lower.match_indices(word).any(|(at, _)| {
        let edge = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        edge(lower[..at].chars().next_back()) && edge(lower[at + word.len()..].chars().next())
    });
    if let Some(why) = unknown_call(language, code) { return Some(why); }
    if let Some(why) = super::hidden_code::reads_unseen(language, code) { return Some(why); }
    if language == "php" && code.contains('`') { return Some("the code starts a program".into()); }
    if matches!(language, "perl" | "ruby") {
        const DOES: &[&str] = &["unlink", "rmdir", "chmod", "chown", "utime", "truncate", "kill", "fork", "exec", "system", "eval", "readpipe", "chroot", "ioctl", "fcntl", "dbmopen", "connect", "bind", "pipe", "spawn", "load", "instance_eval", "class_eval", "kernel", "dir", "trap", "test", "qx", "sysread", "tie"];
        if let Some(word) = DOES.iter().find(|w| has(w)) { return Some(format!("the code uses {word}, and Shibboleet cannot follow it")); }
        if code.contains('`') || ["do \"", "do '", "do $", "&$", "->$", "&{", "*{"].iter().any(|x| code.contains(x)) { return Some("the code calls something Shibboleet cannot see".into()); }
    }
    if ["yaml.load(", "UnsafeLoader", "FullLoader", "yaml.Loader"].iter().any(|x| code.contains(x)) { return Some("the code builds whatever the YAML file says; yaml.safe_load only reads it".into()); }
    let calls_known = matches!(language, "python" | "node" | "php");
    if let Some(word) = WORDS.iter().filter(|w| !(calls_known && matches!(**w, "link" | "mail" | "http" | "net" | "touch" | "mkdir" | "input" | "assert" | "rename" | "sock" | "dl" | "constructor"))).find(|w| if **w == "compile" { has(w) && lower.matches("compile").count() != lower.matches("re.compile(").count() } else { has(w) }) { return Some(format!("the code uses {word}, and Shibboleet cannot follow it")); }
    if let Some(why) = super::loaded_code::unknown_load(language, code) { return Some(why); }
    if language == "perl" && (has("open") || code.contains("%x") || code.contains("<<") || code.contains("|")) { return Some("the code can open files and programs".into()); }
    if language == "ruby" && (code.contains("%x") || has("io") || has("file") || has("fileutils") || has("process") || has("send") || has("method")) { return Some("the code can reach files and programs".into()); }
    if matches!(language, "lua" | "tclsh" | "expect" | "deno") { return Some(format!("Shibboleet cannot look into {language} code")); }
    None
}

/// Whether every statement only shows data.
pub(super) fn sql_only_reads(text: &str) -> bool {
    const FIRST: &[&str] = &["SELECT", "SHOW", "DESCRIBE", "DESC", "EXPLAIN", "USE", "WITH", "VALUES", "TABLE", ".TABLES", ".SCHEMA", ".DATABASES", ".INDEXES", ".INDICES", ".MODE", ".HEADERS", ".HEADER", ".DBINFO", ".WIDTH", ".TIMER", ".EXIT", ".QUIT"];
    const BAD: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "DROP", "ALTER", "CREATE", "TRUNCATE", "GRANT", "REVOKE", "INTO", "OUTFILE", "DUMPFILE", "CALL", "MERGE", "SHUTDOWN", "EXEC", "EXECUTE", "KILL", "BACKUP", "RESTORE", "MYSQL.USER", "MYSQL.GLOBAL_PRIV", "PG_SHADOW", "PG_AUTHID", "PG_USER_MAPPING", "COPY", "ATTACH", "PROGRAM", "HANDLER", "REINDEX", "VACUUM",
    ];
    const WORDS: &[&str] = &["IN", "AS", "AND", "OR", "ON", "FROM", "JOIN", "EXISTS", "ANY", "ALL", "SELECT", "WHERE", "NOT", "USING", "OVER", "FILTER", "BY", "UNION", "WHEN", "THEN", "ELSE", "LIMIT", "BETWEEN", "LIKE", "INTERVAL", "VALUES", "DISTINCT", "EXCEPT", "INTERSECT", "GROUP", "CASE", "ARRAY", "ROW", "SETS", "LATERAL", "EXPLAIN", "IS", "SOME", "HAVING", "OFFSET"];
    const FUNCTIONS: &[&str] = &[
        "COUNT", "SUM", "AVG", "MIN", "MAX", "ROUND", "ABS", "CEIL", "CEILING", "FLOOR", "COALESCE", "NULLIF", "IFNULL", "ISNULL", "CONCAT", "CONCAT_WS", "SUBSTR", "SUBSTRING", "LENGTH", "CHAR_LENGTH", "OCTET_LENGTH", "LOWER", "UPPER", "TRIM", "LTRIM", "RTRIM", "REPLACE", "LEFT", "RIGHT",
        "DATE", "TIME", "DATETIME", "STRFTIME", "JULIANDAY", "DATE_FORMAT", "FROM_UNIXTIME", "UNIX_TIMESTAMP", "NOW", "CURDATE", "CURTIME", "YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "WEEK", "DATE_TRUNC", "DATE_PART", "EXTRACT", "AGE", "TO_CHAR", "TO_TIMESTAMP", "TO_DATE", "DATEDIFF", "TIMESTAMPDIFF",
        "DATE_ADD", "DATE_SUB", "GREATEST", "LEAST", "GROUP_CONCAT", "STRING_AGG", "ARRAY_AGG", "JSON_AGG", "JSONB_AGG", "JSON_EXTRACT", "JSON_BUILD_OBJECT", "ROW_NUMBER", "RANK", "DENSE_RANK", "LAG", "LEAD", "FIRST_VALUE", "LAST_VALUE", "STDDEV", "VARIANCE", "MOD", "POWER", "SQRT", "RANDOM", "MD5",
        "HEX", "CAST", "CONVERT", "FORMAT", "VERSION", "DATABASE", "SCHEMA", "USER", "CURRENT_USER", "SESSION_USER", "CURRENT_DATABASE", "CURRENT_SCHEMA", "OBJ_DESCRIPTION", "COL_DESCRIPTION", "TO_REGCLASS", "ARRAY_LENGTH", "UNNEST", "GENERATE_SERIES", "REGEXP_REPLACE", "SPLIT_PART", "POSITION", "STRPOS",
        "LPAD", "RPAD", "TYPEOF", "TOTAL", "CHANGES", "SQLITE_VERSION", "LAST_INSERT_ROWID", "INET_NTOA", "FOUND_ROWS", "CONNECTION_ID", "INSTR", "CHAR", "QUOTE", "FIND_IN_SET", "IF", "IIF", "CURRENT_SETTING", "TXID_CURRENT", "PG_SIZE_PRETTY", "PG_DATABASE_SIZE", "PG_TOTAL_RELATION_SIZE", "PG_RELATION_SIZE",
        "PG_TABLE_SIZE", "PG_INDEXES_SIZE", "PG_IS_IN_RECOVERY", "PG_BACKEND_PID", "PG_POSTMASTER_START_TIME", "PG_COLUMN_SIZE", "PG_BLOCKING_PIDS", "INTEGER", "INT", "REAL", "TEXT", "DECIMAL", "NUMERIC", "VARCHAR", "FLOAT", "TOSTRING", "TODATE", "UNIQ", "FORMATREADABLESIZE", "TABLE_INFO", "INDEX_LIST", "INDEX_INFO", "FOREIGN_KEY_LIST",
    ];
    const PRAGMAS: &[&str] = &["TABLE_INFO", "INDEX_LIST", "INDEX_INFO", "FOREIGN_KEY_LIST", "DATABASE_LIST", "INTEGRITY_CHECK", "QUICK_CHECK", "USER_VERSION", "JOURNAL_MODE", "PAGE_COUNT", "PAGE_SIZE", "TABLE_LIST", "COMPILE_OPTIONS", "ENCODING", "FREELIST_COUNT"];
    if text.contains("/*") { return false; }
    let Some(statements) = statements(text) else { return false };
    statements.iter().all(|statement| {
        let upper = statement.to_ascii_uppercase();
        let upper = upper.trim();
        if let Some(rest) = upper.strip_prefix('\\') {
            let word = rest.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or_default();
            return !rest.contains('\\') && !rest.contains(['`', '|']) && (word.starts_with('D') || ["L", "X", "CONNINFO", "TIMING", "Q", "Z", "SF", "SV", "DT"].contains(&word));
        }
        // psql runs programs with \g |x, mysql with \! x.
        let upper = ["\\GX", "\\G", "\\X"].iter().find_map(|end| upper.strip_suffix(end)).unwrap_or(upper);
        if upper.contains(['\\', '`']) && (upper.contains('\\') || upper.matches('`').count() % 2 == 1) { return false; }
        let words: Vec<&str> = upper.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.').filter(|w| !w.is_empty()).collect();
        let first = words.first().copied().unwrap_or_default();
        if first == "PRAGMA" { return !upper.contains('=') && (!upper.contains('(') || words.get(1).is_some_and(|p| p.starts_with("TABLE_") || p.starts_with("INDEX_") || *p == "FOREIGN_KEY_LIST")) && words.get(1).is_some_and(|p| PRAGMAS.contains(p)); }
        let calls_known = upper.match_indices('(').all(|(at, _)| {
            let before = upper[..at].trim_end();
            let name = before.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or_default();
            name.is_empty() || WORDS.contains(&name) || FUNCTIONS.contains(&name) || name.starts_with("PG_STAT") || name.starts_with("PG_GET_")
        });
        FIRST.contains(&first) && calls_known && !words.iter().any(|w| BAD.contains(w))
    })
}

/// The statements of an SQL text with the strings taken out. None: Shibboleet cannot be sure where they end.
fn statements(text: &str) -> Option<Vec<String>> {
    let mut all = Vec::new();
    let mut one = String::new();
    let mut quote: Option<char> = None;
    for line in text.lines() {
        if quote.is_none() && one.trim().is_empty() && line.trim_start().starts_with(['\\', '.']) { all.push(line.trim().to_owned()); continue; }
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            match quote {
                Some(q) if c == q => { quote = None; one.push(c); }
                Some(_) if c == '\\' => return None,
                Some(_) => {}
                None => match c {
                    '\'' | '"' => { quote = Some(c); one.push(c); }
                    '-' if chars.peek() == Some(&'-') => break,
                    '$' if chars.peek().is_some_and(|c| *c == '$') => return None,
                    ';' => all.push(std::mem::take(&mut one)),
                    c => one.push(c),
                },
            }
        }
        if quote.is_none() { one.push('\n'); }
    }
    if quote.is_some() { return None; }
    all.push(one);
    all.retain(|s| !s.trim().is_empty());
    Some(all)
}

impl State {
    /// What a word can stand for. `None`: only the shell will know.
    pub(super) fn expand(&self, word: &str, home: Option<&str>) -> Option<Vec<String>> {
        if word.contains(PROCSUBST) { return None; }
        // In single quotes $x is just text.
        if !word.contains(SUBST) && !self.live.iter().any(|l| l.contains(word)) { return Some(vec![word.to_owned()]); }
        let mut out = vec![String::new()];
        let mut rest = word;
        while !rest.is_empty() {
            let mut add = |all: &[String]| {
                let mut next = Vec::new();
                for start in &out { for value in all { next.push(format!("{start}{value}")); } }
                out = next;
                out.len() <= MOST
            };
            if let Some(after) = rest.strip_prefix(SUBST) {
                match self.computed {
                    Computed::Unknown => return None,
                    Computed::Temporary if word.starts_with(SUBST) => { add(&["/tmp/tmp.new".to_owned()]); }
                    Computed::Temporary => return None,
                    Computed::Here => { let here = self.cwd.clone().filter(|c| !c.is_empty())?; if !add(&here) { return None; } }
                    // The value cannot hold a slash that leads elsewhere.
                    Computed::Tame | Computed::Number => { add(&["1".to_owned()]); }
                }
                rest = after;
                continue;
            }
            let Some(after) = rest.strip_prefix('$') else {
                let end = [rest.find('$'), rest.find(SUBST)].into_iter().flatten().min().unwrap_or(rest.len());
                add(&[rest[..end].to_owned()]);
                rest = &rest[end..];
                continue;
            };
            let (name, after) = if let Some(inner) = after.strip_prefix('{') {
                let end = inner.find('}')?;
                (&inner[..end], &inner[end + 1..])
            } else {
                let end = after.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(after.len());
                if end == 0 {
                    // $$, $? and $# are numbers.
                    if let Some(after) = after.strip_prefix(['$', '?', '#', '!']) { add(&["1".to_owned()]); rest = after; continue; }
                    return None;
                }
                (&after[..end], &after[end..])
            };
            let known = match name {
                "HOME" if !self.vars.contains_key("HOME") => vec![home.unwrap_or("~").to_owned()],
                "RANDOM" | "SECONDS" | "UID" | "EUID" | "PPID" | "LINENO" => vec!["1".into()],
                "PWD" if !self.vars.contains_key("PWD") => self.cwd.clone().filter(|c| !c.is_empty())?,
                _ if self.unknown.contains(name) => return None,
                _ => self.vars.get(name)?.clone(),
            };
            if !add(&known) { return None; }
            rest = after;
        }
        Some(out)
    }

    /// Give a variable a value. `sure`: this certainly happens, and before what follows.
    pub(super) fn assign(&mut self, name: &str, values: Option<Vec<String>>, sure: bool) {
        let values = values.filter(|v| v.len() <= MOST && !v.iter().any(|x| x.contains('\u{1}')));
        if sure && !self.mixed {
            self.unknown.remove(name);
            match values { Some(values) => { self.vars.insert(name.to_owned(), values); } None => { self.vars.remove(name); self.unknown.insert(name.to_owned()); } }
            return;
        }
        match (values, self.vars.get_mut(name)) {
            (Some(values), Some(known)) => { for v in values { if !known.contains(&v) { known.push(v); } } }
            _ => { self.vars.remove(name); self.unknown.insert(name.to_owned()); }
        }
    }

    /// The shell goes to one of these folders, if this part of the command runs at all.
    pub(super) fn go(&mut self, to: Option<Vec<String>>, sure: bool) {
        let old = self.cwd.take();
        let both = |a: Option<Vec<String>>, b: Option<Vec<String>>| match (a, b) { (Some(mut a), Some(b)) => { for x in b { if !a.contains(&x) { a.push(x); } } Some(a) } _ => None };
        // An empty list stands for the home folder of a new shell; it cannot be joined with others.
        let joinable = |x: &Option<Vec<String>>| x.as_ref().is_some_and(|x| !x.is_empty());
        if sure && !self.mixed { self.fallback = Some(old); self.cwd = to; }
        else if joinable(&old) && joinable(&to) { self.cwd = both(old, to); }
        else { self.cwd = None; }
    }

    /// If cd fails, everything behind ; still runs, in the old folder.
    fn after_failed_cd(&mut self) {
        let Some(old) = self.fallback.take() else { return };
        if self.strict { return; }
        self.cwd = match (self.cwd.take(), old) {
            (Some(mut new), Some(old)) if !new.is_empty() && !old.is_empty() => { for x in old { if !new.contains(&x) { new.push(x); } } Some(new) }
            _ => None,
        };
    }
}

/// What the output of a command inside $( ) can look like.
fn output_of(body: &str) -> Computed {
    let Ok(lexed) = lex(body) else { return Computed::Unknown };
    let segments = &lexed.segments;
    let plain = lexed.substitutions.is_empty() && !lexed.background && segments.iter().skip(1).all(|s| s.piped_in) && segments.iter().all(|s| s.redirects.iter().all(|(op, to)| to == "/dev/null" || op == "<"));
    let Some(last) = segments.last().filter(|_| plain) else { return Computed::Unknown };
    let words = strings(&last.words);
    let args = words.get(1..).unwrap_or_default();
    match (words.first().copied().unwrap_or_default(), segments.len()) {
        ("wc", _) if args.iter().all(|a| ["-l", "-c", "-w", "-m"].contains(a)) => Computed::Number,
        ("grep", _) if args.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c')) && args.iter().filter(|a| !a.starts_with('-')).count() <= 2 && !args.iter().any(|a| a.contains('r') && a.starts_with('-')) => Computed::Number,
        ("pgrep" | "pidof", 1) if !args.iter().any(|a| a.starts_with('-') && a.contains(['l', 'a', 'd', 'S', 'F'])) => Computed::Number,
        ("nproc", 1) if args.is_empty() => Computed::Number,
        ("id", 1) if matches!(args, ["-u" | "-g"]) => Computed::Number,
        ("date", 1) if args.iter().all(|a| ["-u", "+%s", "+%s%N", "+%N", "+%H", "+%M", "+%Y", "+%u"].contains(a)) => Computed::Number,
        ("stat", 1) if args.len() == 3 && args[0] == "-c" && ["%s", "%Y", "%u", "%g", "%h"].contains(&args[1]) => Computed::Number,
        ("date", 1) if reads("date", args) && !args.iter().any(|a| a.contains(['/', '~', '$', ' ', '-']) && a.contains(['/', '~', '$']) || a.contains("..") || a.contains("%D") || a.contains("%x")) => Computed::Tame,
        ("hostname" | "whoami", 1) if args.is_empty() || args == ["-s"] => Computed::Tame,
        ("uname", 1) if reads("uname", args) => Computed::Tame,
        ("id", 1) if matches!(args, ["-un" | "-gn"]) => Computed::Tame,
        ("git", 1) if matches!(args, ["rev-parse", "--short", "HEAD"] | ["rev-parse", "HEAD"] | ["rev-parse", "--abbrev-ref", "HEAD"] | ["branch", "--show-current"]) => Computed::Tame,
        ("pwd", 1) if args.is_empty() => Computed::Here,
        ("mktemp", 1) if args.iter().all(|a| ["-d", "-q", "-u", "-qd", "-dq"].contains(a)) => Computed::Temporary,
        _ => Computed::Unknown,
    }
}

impl Place {
    /// The full path, or with a ~ in front if the home folder is not known.
    pub(super) fn at_home(&self, rest: &str) -> Option<String> {
        if let Some(home) = &self.home { return Some(normalized(&format!("{home}/{rest}"))); }
        let mut depth = 0i32;
        for part in rest.split('/') {
            depth += match part { "" | "." => 0, ".." => -1, _ => 1 };
            if depth < 0 { return None; }
        }
        Some(format!("~{}", normalized(rest).trim_end_matches('/')))
    }

    pub(super) fn full(&self, state: &State, path: &str) -> Option<Vec<String>> {
        if path.starts_with('/') { return Some(vec![normalized(path)]); }
        if path == "~" { return Some(vec![self.at_home("")?]); }
        if let Some(rest) = path.strip_prefix("~/") { return Some(vec![self.at_home(rest)?]); }
        if path.starts_with('~') { return None; }
        let folders = state.cwd.as_ref()?;
        if folders.is_empty() { return Some(vec![self.at_home(path)?]); }
        folders.iter().map(|folder| match folder.strip_prefix('~') {
            Some(rest) => self.at_home(&format!("{}/{path}", rest.trim_start_matches('/'))),
            None => Some(normalized(&format!("{folder}/{path}"))),
        }).collect()
    }

    /// Whether a file may be written, changed or deleted without a question.
    pub(super) fn target(&self, state: &mut State, word: &str, how: How) -> Check {
        state.acted = true;
        state.wrote = true;
        let unclear = || ask(format!("Shibboleet cannot tell beforehand which file {} is", short(word)));
        let Some(paths) = state.expand(word, self.home.as_deref()) else { return unclear() };
        for path in paths {
            if matches!(path.as_str(), "" | "-" | "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty" | "/dev/zero") || path.strip_prefix("/dev/fd/").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) { continue; }
            let Some(all) = self.full(state, &path) else { return unclear() };
            for full in all {
                if state.linked.iter().any(|f| f == "/" || full == *f || under(&full, &[f.as_str()])) { return ask(format!("an earlier part of the command may have put a link in the way of {full}")); }
                self.file(&full, how)?;
            }
        }
        Ok(())
    }

    pub(super) fn file(&self, path: &str, how: How) -> Check {
        if is_login_file(path) { return ask(format!("{path} runs at login or decides who may log in and how")); }
        if path.ends_with("/config") && self.folders.iter().any(|f| under(path, &[f.as_str()])) { return ask(format!("{path} could be the settings of a Git project, which start programs")); }
        if path.ends_with("/HEAD") { return ask(format!("{path} can turn a folder into a Git project whose settings start programs")); }
        if how.writes() && how != How::Delete {
            if super::loaded_code::starts_with_python(path) { return ask(format!("every Python that starts there would run {path}")); }
            // In the folder where everybody starts something, such a file waits for its victim.
            let shared = path.rsplit_once('/').filter(|(folder, _)| TEMPORARY.contains(folder)).map(|(_, name)| name);
            if shared.is_some_and(|name| super::loaded_code::is_python(name) && super::loaded_code::takes_a_place(name, &[])) { return ask(format!("Python would load {path} instead of its own module; another name or a folder of its own avoids that")); }
        }
        self.written.lock().unwrap_or_else(|e| e.into_inner()).push((path.to_owned(), how));
        if is_temporary(path) { return Ok(()); }
        let own_home = self.root && path != "/root" && under(path, &["/root"]);
        if has_glob(path) {
            // The pattern can stand for everything below the last fixed folder.
            let fixed: Vec<&str> = path.split('/').take_while(|part| !has_glob(part)).collect();
            let fixed = fixed.join("/");
            let reaches = |p: &&str| p.starts_with(&format!("{fixed}/"));
            if !path.starts_with('~') && (matches!(fixed.as_str(), "" | "/home") || SYSTEM_PATHS.iter().any(&reaches) || MORE_SYSTEM.iter().any(reaches)) {
                return ask(format!("the pattern {path} can reach system files"));
            }
        }
        let opened = self.folders.iter().any(|f| path != f && under(path, &[f.as_str()]));
        if !(own_home || opened && how == How::Change) && (is_system_path(path) || under(path, MORE_SYSTEM)) { return ask(format!("writes into the system path {path}")); }
        match how {
            How::Create | How::Absent | How::Project | How::ProjectWork => Ok(()),
            How::Change if opened => Ok(()),
            How::Change => {
                let folder = path.rsplit_once('/').map(|(folder, _)| folder.to_owned()).filter(|f| f.starts_with('/') && !has_glob(f) && grant_refusal(f).is_none());
                Err(Doubt { why: format!("changes the file {path}"), offer: folder.map_or(Offer::Nothing, Offer::Folder), script: None })
            }
            How::Delete => ask(format!("deletes {path}")),
            How::Permissions if opened => Ok(()),
            How::Permissions => ask(format!("changes the permissions of {path}")),
        }
    }

    pub(super) fn walk(&self, command: &str, state: &mut State, depth: usize) -> Check {
        if depth > 6 { return ask("the command is nested too deeply to look into"); }
        if command.contains("/dev/tcp/") || command.contains("/dev/udp/") { return ask("the shell opens a network connection"); }
        let lexed = match lex(command) {
            Ok(lexed) => lexed,
            Err(why) => return ask(format!("the command cannot be taken apart ({why})")),
        };
        let kinds: Vec<Computed> = lexed.substitutions.iter().map(|b| output_of(b)).collect();
        let outer = std::mem::replace(&mut state.computed, match kinds.split_first() {
            None => Computed::Number,
            Some((first, rest)) if rest.iter().all(|k| k == first) => *first,
            Some(_) if kinds.iter().all(|k| matches!(k, Computed::Tame | Computed::Number)) => Computed::Tame,
            Some(_) => Computed::Unknown,
        });
        let live = std::mem::take(&mut state.live);
        let before = state.clone();
        self.segments(&lexed, state, depth)?;
        // What stands later can run earlier: a loop comes around, a function is called.
        let moves = lexed.segments.iter().any(|s| s.words.iter().any(|w| matches!(w.as_str(), "cd" | "pushd" | "popd" | "read" | "export" | "local" | "declare" | "for") || w.contains('=')));
        if lexed.loops || !lexed.substitutions.is_empty() && moves {
            let mut again = State { mixed: true, acted: before.acted || state.wrote, ..state.clone() };
            self.segments(&lexed, &mut again, depth)?;
            for body in &lexed.substitutions { self.walk(body, &mut again.clone(), depth + 1)?; }
            state.cwd = again.cwd;
            state.vars = again.vars;
            state.unknown = again.unknown;
        }
        for body in &lexed.substitutions { self.walk(body, &mut before.clone(), depth + 1)?; }
        state.computed = outer;
        state.live = live;
        Ok(())
    }

    fn segments(&self, lexed: &Lexed, state: &mut State, depth: usize) -> Check {
        let mut inside: Vec<(usize, State)> = Vec::new();
        for (at, segment) in lexed.segments.iter().enumerate() {
            self.leave(state, &mut inside, at);
            // The outermost ( ) first.
            let mut opened: Vec<usize> = lexed.scopes.iter().filter(|(from, to)| *from == at && to > from).map(|(_, to)| *to).collect();
            opened.sort_unstable_by(|a, b| b.cmp(a));
            for to in opened { inside.push((to, state.clone())); }
            let exits = segment.after_bad && matches!(segment.words.first().map(String::as_str), Some("exit" | "return"));
            if exits { state.fallback = None; }
            else if !segment.after_ok { state.after_failed_cd(); }
            state.live = segment.live.clone();
            state.feeds = segment.piped_in.then(|| at.checked_sub(1).and_then(|i| lexed.segments.get(i))).flatten().is_some_and(|before| {
                matches!(before.words.first().map(String::as_str), Some("echo" | "printf" | "yes" | "true" | ":")) && before.redirects.is_empty() && {
                    let live = std::mem::replace(&mut state.live, before.live.clone());
                    let known = before.words.iter().all(|w| state.expand(w, self.home.as_deref()).is_some());
                    state.live = live;
                    known
                }
            });
            let outer = state.kept;
            state.kept = outer || goes_into_a_file(&lexed.segments[at..]);
            for (_, sum) in lexed.sums.iter().filter(|(i, _)| *i == at) { self.sum(sum, state)?; }
            self.segment(segment, state, depth)?;
            state.kept = outer;
            self.note_code(&lexed.segments, at, state);
        }
        self.leave(state, &mut inside, usize::MAX);
        for (_, sum) in lexed.sums.iter().filter(|(i, _)| *i >= lexed.segments.len()) { self.sum(sum, state)?; }
        Ok(())
    }

    /// Read the text that this part puts into a file: cat > x.js <<EOF, cat <<EOF | tee x.js
    fn note_code(&self, segments: &[Segment], at: usize, state: &State) {
        let copies = |s: &Segment| s.words.iter().find(|w| !is_assignment(w) && !matches!(w.as_str(), "{" | "do" | "then" | "else" | "sudo")).map(|w| basename(w).to_owned());
        let text = |s: &Segment| match copies(s).as_deref() {
            Some("cat" | "tee") if !s.heredocs.is_empty() => Some(s.heredocs.concat()),
            Some("echo" | "printf") => Some(s.words[1..].join(" ").replace("\\n", "\n").replace("\\t", "\t") + "\n"),
            _ => None,
        };
        let segment = &segments[at];
        // { cat <<EOF; echo; } > x.js: the file belongs to the end of the group.
        let text = if segment.words.iter().all(|w| matches!(w.as_str(), "}" | "done" | "fi" | "esac")) { segments[..at].iter().filter_map(text).collect() } else { text(segment).unwrap_or_default() };
        if text.is_empty() { return; }
        let pipe = segments[at + 1..].iter().take_while(|s| s.piped_in && matches!(copies(s).as_deref(), Some("cat" | "tee"))).count();
        for s in &segments[at..=at + pipe] {
            let redirected = s.redirects.iter().filter(|(op, _)| op != "<").map(|(op, to)| (to, op.contains(">>")));
            let adds = s.words.iter().any(|w| w == "-a" || w == "--append");
            let teed = s.words.iter().skip_while(|w| basename(w) != "tee").skip(1).filter(|w| !w.starts_with('-')).map(|w| (w, adds));
            for (word, adds) in redirected.chain(teed) {
                let paths = state.expand(word, self.home.as_deref()).unwrap_or_default();
                for path in paths.iter().filter_map(|path| self.full(state, path)).flatten() {
                    super::code_files::note(&mut self.code.lock().unwrap_or_else(|e| e.into_inner()), &path, &text, adds);
                }
            }
        }
    }

    /// Behind the ) everything is as it was before the (.
    fn leave(&self, state: &mut State, inside: &mut Vec<(usize, State)>, at: usize) {
        while inside.last().is_some_and(|(to, _)| *to <= at) {
            let Some((_, old)) = inside.pop() else { break };
            *state = State { acted: state.acted, wrote: state.wrote, linked: std::mem::take(&mut state.linked), brought: std::mem::take(&mut state.brought), ..old };
        }
    }

    /// The shell looks into the values of variables again when it calculates, and runs what it finds there.
    pub(super) fn sum(&self, text: &str, state: &mut State) -> Check {
        let number = |v: &String| !v.starts_with(|c: char| c.is_ascii_alphabetic()) && v.chars().all(|c| c.is_ascii_hexdigit() || "xX+-. #".contains(c));
        let unclear = |what: &str| ask(format!("the shell calculates with {what}, and a value there can run a command; use [ ] or check the value first"));
        let runs = text.contains("$(") && !text.contains("$((") || text.contains('`') || text.contains(SUBST);
        if runs && !matches!(state.computed, Computed::Number | Computed::Tame) { return unclear("the output of a command"); }
        let clean = { let mut out = String::new(); let mut rest = text; while let Some(at) = rest.find("$(") { out.push_str(&rest[..at]); let chars: Vec<char> = rest[at + 1..].chars().collect(); let mut deep = 0; let mut end = chars.len(); for (i, c) in chars.iter().enumerate() { match c { '(' => deep += 1, ')' => { deep -= 1; if deep == 0 { end = i + 1; break; } } _ => {} } } let skipped: usize = chars[..end].iter().map(|c| c.len_utf8()).sum(); out.push('1'); rest = &rest[at + 1 + skipped..]; } out + rest };
        let clean = clean.replace(SUBST, "1");
        if clean.contains(['\'', '"', '\\']) { return unclear("quotes in it"); }
        let bytes = clean.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i] as char;
            if c.is_ascii_digit() { while i < bytes.len() && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'#') { i += 1; } continue; }
            if !(c.is_ascii_alphabetic() || c == '_') { i += 1; continue; }
            let from = i;
            while i < bytes.len() && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_') { i += 1; }
            let name = &clean[from..i];
            let rest = clean[i..].trim_start();
            let set = rest.starts_with('=') && !rest.starts_with("==");
            if (set || rest.starts_with("++") || rest.starts_with("--") || rest.get(1..2) == Some("=")) && steers_programs(name, "\u{0}") { return ask(format!("setting {name} can make another program run")); }
            if set { state.assign(name, Some(vec!["1".into()]), true); continue; }
            if matches!(name, "RANDOM" | "SECONDS" | "UID" | "EUID" | "PPID" | "LINENO" | "COLUMNS" | "LINES" | "EPOCHSECONDS" | "BASHPID" | "OPTIND" | "SHLVL") { continue; }
            let known = !state.unknown.contains(name) && state.vars.get(name).is_some_and(|all| all.iter().all(number));
            if !known { return unclear(name); }
        }
        // Arguments of a script or function.
        for (at, _) in clean.match_indices('$') {
            let next = clean[at + 1..].trim_start_matches('{').chars().next().unwrap_or(' ');
            if next.is_ascii_digit() && !clean[at + 1..].starts_with("{#") || "@*!".contains(next) { return unclear("an argument"); }
        }
        Ok(())
    }

    /// The same for a word whose quotes are already gone, so that a $( in it is only text now.
    pub(super) fn sum_of_text(&self, text: &str, state: &mut State) -> Check {
        if text.contains("$(") || text.contains('`') { return ask("the shell would run a command inside of a calculation"); }
        self.sum(text, state)
    }

    /// ${name[…]}, ${name:…} and ${name:=…} calculate or set something.
    fn braces(&self, word: &str, state: &mut State) -> Check {
        for (at, _) in word.match_indices("${") {
            let inner = &word[at + 2..];
            let inner = &inner[..inner.rfind('}').unwrap_or(inner.len())];
            let name: String = inner.trim_start_matches(['#', '!']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            let mut rest = &inner[inner.find(name.as_str()).unwrap_or(0) + name.len()..];
            if let Some(inside) = rest.strip_prefix('[') {
                let Some(end) = inside.find(']') else { return ask("Shibboleet cannot read a ${ }") };
                if !matches!(&inside[..end], "@" | "*") { self.sum_of_text(&inside[..end], &mut state.clone())?; }
                rest = &inside[end + 1..];
            }
            if rest.starts_with(":=") || rest.starts_with('=') { bind(state, &name)?; if steers_programs(&name, "\u{0}") { return ask(format!("setting {name} can make another program run")); } }
            else if let Some(offset) = rest.strip_prefix(':').filter(|r| !r.starts_with(['-', '+', '?', '='])) { self.sum_of_text(offset.split('}').next().unwrap_or(offset), &mut state.clone())?; }
        }
        Ok(())
    }

    fn segment(&self, segment: &Segment, state: &mut State, depth: usize) -> Check {
        for (op, target) in &segment.redirects {
            if op != "<" { self.target(state, target, How::Change)?; }
        }
        for word in segment.live.iter().chain(segment.redirects.iter().map(|(_, to)| to)) { self.braces(word, state)?; }
        let mut words: &[String] = &segment.words;
        // Loops give their variable a value before anything uses it.
        while words.first().is_some_and(|w| matches!(w.as_str(), "do" | "then" | "else" | "!" | "{")) { words = &words[1..]; }
        match words.first().map(String::as_str) {
            Some("for" | "select") => {
                let Some(name) = words.get(1).filter(|n| *n != "((") else { return Ok(()) };
                bind(&mut state.clone(), name)?;
                let mut all = Vec::new();
                let mut known = words.get(2).is_some_and(|w| w == "in") && words[0] == "for";
                for word in words.get(3..).unwrap_or_default() {
                    match state.expand(word, self.home.as_deref()) {
                        // Without quotes the shell makes several words of one value.
                        Some(values) if segment.loose.contains(word) => all.extend(values.iter().flat_map(|v| v.split_whitespace().map(str::to_owned))),
                        Some(values) => all.extend(values),
                        None => known = false,
                    }
                }
                let values = Some(all).filter(|a| known && !a.is_empty());
                if values.is_some() && !state.vars.contains_key(name) && !state.mixed { state.assign(name, values, true); } else { state.assign(name, values, false); }
                return Ok(());
            }
            Some("function") => {
                if let Some(name) = words.get(1) { self.define(state, name.trim_end_matches(CALL), segment.sure)?; }
                if words.len() <= 2 { return Ok(()); }
                words = &words[2..];
            }
            Some(word) if word.len() > 2 && word.ends_with(CALL) => {
                self.define(state, word.trim_end_matches(CALL), segment.sure)?;
                words = &words[1..];
            }
            Some("case") => return Ok(()),
            _ => {}
        }
        if words.is_empty() { return Ok(()); }
        // while IFS= read -r line: the setting holds for this one word only.
        if words.len() > 1 && words[0].starts_with("IFS=") && words[1] == "read" { words = &words[1..]; }
        if matches!(words, [w, i, r, ..] if matches!(w.as_str(), "while" | "until" | "if") && i.starts_with("IFS=") && r == "read") { words = &words[2..]; }
        let inner = match unwrap_wrappers(words, depth) {
            Ok(inner) => inner,
            Err(why) => return ask(why),
        };
        let removed = &words[..words.len() - inner.len().min(words.len())];
        let project = inner.first().is_some_and(|w| PROJECT.contains(&basename(w))) || matches!(inner.as_slice(), [python, m, tool, ..] if python.starts_with("python") && m == "-m" && PROJECT.contains(&tool.as_str()));
        let own_modules = |name: &str, value: &str| name == "PYTHONPATH" && value.split(':').all(|p| !p.starts_with(['/', '~', '$', '\u{1}']) && !p.contains(".."));
        for word in removed.iter().filter(|w| is_assignment(w)) {
            let (name, value) = word.split_once('=').unwrap_or_default();
            if steers_programs(name, value) && !(project && (only_for_projects(name) || own_modules(name, value))) { return ask(format!("setting {name} can make another program run")); }
            // Later the shell can take this text for code, for example when it calculates.
            if value.contains("$(") || value.contains('`') { return ask(format!("{name} gets a text with a command in it, which the shell could run later")); }
        }
        if inner.is_empty() && removed.iter().all(|w| is_assignment(w)) {
            for word in removed {
                let (name, value) = word.split_once('=').unwrap_or_default();
                let value = state.expand(value, self.home.as_deref()).filter(|_| !value.contains("${()}"));
                state.assign(name, value, segment.sure);
            }
            return Ok(());
        }
        let ran_by = |names: &[&str]| removed.iter().any(|w| names.contains(&basename(w)));
        if ran_by(&["sudo", "doas", "run0", "pkexec"]) {
            // The saved password must not turn into a way to read everything on the server.
            const STATUS: &[&str] = &["ufw", "iptables", "ip6tables", "nft", "firewall-cmd", "ss", "netstat", "systemctl", "service", "rc-service", "lsblk", "blkid", "fdisk", "lvs", "vgs", "pvs", "dmidecode", "id", "whoami", "true", "uptime", "df", "docker", "podman", "fail2ban-client", "nginx", "apachectl", "apache2ctl", "sshd", "smartctl", "mdadm", "zpool", "netplan", "aa-status", "getenforce", "sestatus", "lsof", "crictl", "certbot"];
            let known = inner.first().is_some_and(|w| STATUS.contains(&w.as_str()) && reads(w, &strings(&inner[1..])));
            if !known { return ask("runs with administrator rights, which show files this account may not see"); }
        }
        if ran_by(&["watch"]) {
            let at = removed.iter().position(|w| basename(w) == "watch").unwrap_or_default();
            let rest = strings(&removed[at + 1..]);
            let Ok((_, from)) = Spec::new(WATCH).parse(&rest, true) else { return ask("Shibboleet does not know this use of watch") };
            for word in &removed[at + 1 + from..] { self.frozen(word, segment, state)?; }
            return self.walk(&rest[from..].join(" "), &mut state.clone(), depth + 1);
        }
        if ran_by(&["flock"]) { if let Some(file) = removed.last() { self.target(state, file, How::Create)?; } }
        let trivial = |w: &String| is_assignment(w) || w.starts_with('-') || matches!(w.as_str(), "exec" | "command" | "if" | "then" | "else" | "fi" | "do" | "done" | "{" | "}" | "!" | "while" | "until" | "elif" | "time") || w.ends_with(CALL);
        if ran_by(ARGV_WRAPPERS) || ran_by(&["chroot", "su", "coproc"]) || removed.iter().any(|w| basename(w).starts_with("ld-")) || inner.is_empty() && !removed.iter().all(trivial) {
            // `command -v x` comes back empty as well, `env` and `xargs` alone only print.
            let prints = matches!(removed, [one] if one == "env" || one == "xargs") || removed.first().is_some_and(|w| w == "command") && removed.iter().any(|w| w == "-v" || w == "-V");
            if !prints { return ask("Shibboleet cannot see which program this will start"); }
        }
        if ran_by(&["strace", "ltrace", "time"]) && removed.iter().any(|w| w.starts_with('-') && (w.starts_with("--output") || !w.starts_with("--") && w.contains('o'))) { return ask("writes a report into a file"); }
        // What was typed or printed in a terminal, passwords included, belongs to the person.
        let listed = inner.first().is_some_and(|w| matches!(w.as_str(), "ls" | "stat" | "readlink" | "test" | "["));
        if !listed && inner.iter().any(|w| is_terminal_device(w)) || segment.redirects.iter().any(|(_, w)| is_terminal_device(w) && w != "/dev/tty") { return ask("reads or writes a terminal directly"); }
        if inner.is_empty() && removed.last().is_some_and(|w| w == "exec") && !(segment.redirects.is_empty() && segment.heredocs.is_empty()) { return ask("redirects everything the shell does from now on"); }
        let Some((first, args)) = inner.split_first() else { return Ok(()) };
        let fed = ran_by(&["xargs"]);
        let name = match first.rsplit_once('/') {
            None => first.as_str(),
            Some((folder, name)) if PROGRAM_FOLDERS.contains(&normalized(folder).as_str()) && folder.starts_with('/') => name,
            Some((folder, name)) if !fed && (PROJECT.contains(&name) && ["node_modules/.bin", "vendor/bin", "venv/bin", ".venv/bin", "env/bin"].iter().any(|f| folder.ends_with(f)) || matches!(first.as_str(), "./gradlew" | "./mvnw")) =>
                return self.project(name, &strings(args), state),
            Some(_) if fed => return ask("Shibboleet has not looked into this program"),
            Some(_) => return self.script(state, first, ""),
        };
        // Only the bare name means the function: `command x` is the program.
        if state.functions.contains(name) && removed.iter().all(trivial) && !ran_by(&["command", "exec"]) && !first.contains('/') { return Ok(()); }
        self.secrets(name, args, segment, state)?;
        self.loose(name, args, segment, state)?;
        if state.kept { if let Some(why) = super::hidden_code::shell_makes_unseen(name, args) { return ask(why); } }
        self.program(name, args, segment, state, depth, fed)
    }

    /// Files with passwords can also be named by a pattern or a variable.
    fn secrets(&self, name: &str, args: &[String], segment: &Segment, state: &State) -> Check {
        use super::private_files::{is_private, only_names, pattern_shows};
        if only_names(name) || matches!(name, "cd" | "pushd" | "export" | "local" | "declare" | "[[" | "for" | "printf" | "ps" | "kill") { return Ok(()); }
        let wide = matches!(name, "grep" | "egrep" | "fgrep" | "zgrep") && args.iter().any(|a| a == "--recursive" || a == "--dereference-recursive" || a.starts_with('-') && !a.starts_with("--") && a.contains(['r', 'R']))
            || matches!(name, "rg" | "ag") && args.iter().any(|a| matches!(a.as_str(), "--hidden" | "-." | "-uu" | "-uuu" | "--no-ignore" | "-u"));
        for word in args.iter().chain(segment.redirects.iter().filter(|(op, _)| op == "<").map(|(_, to)| to)) {
            if word.len() > 4096 || word.contains('\n') { continue; }
            let doubt = || ask(format!("{} may hold passwords or keys", short(word)));
            let Some(values) = state.expand(word, self.home.as_deref()) else {
                // The unknown part comes right behind the home folder: that is where .ssh is.
                let fixed = &word[..word.find(['$', '\u{1}']).unwrap_or(word.len())];
                let home = word.starts_with("$HOME/$") || word.starts_with("${HOME}/$") || word.starts_with(&format!("$HOME/{SUBST}"));
                let there = fixed == "~/" || fixed == "/root/" || fixed == "/etc/" || fixed == "/" || self.home.as_ref().is_some_and(|h| fixed == format!("{h}/")) || fixed.strip_prefix("/home/").is_some_and(|r| r.matches('/').count() <= 1);
                if home || there || fixed.rsplit('/').next().is_some_and(|last| last.starts_with('.') && last.len() < 4 && fixed.contains('/')) { return doubt(); }
                continue;
            };
            for value in values {
                if !value.contains(char::is_whitespace) && (value != *word && is_private(&value) || pattern_shows(&value)) { return doubt(); }
                if wide && (matches!(value.trim_end_matches('/'), "" | "~" | "/root" | "/home") && !value.is_empty() || self.home.as_ref().is_some_and(|h| value.trim_end_matches('/') == h) || value.strip_prefix("/home/").is_some_and(|r| !r.trim_end_matches('/').contains('/'))) {
                    return ask(format!("looks into every file of {}, also into those with passwords and keys", short(word)));
                }
            }
        }
        Ok(())
    }

    /// Values outside of quotes can turn into options nobody has seen, and so can file names.
    fn loose(&self, name: &str, args: &[String], segment: &Segment, state: &State) -> Check {
        const SAFE: &[&str] = &["ls", "cat", "echo", "printf", "head", "tail", "wc", "stat", "file", "du", "df", "test", "[", "[[", "((", "grep", "egrep", "fgrep", "zgrep", "zcat", "basename", "dirname", "readlink", "realpath", "md5sum", "sha1sum", "sha256sum",
            "sha512sum", "cut", "tr", "cd", "ps", "id", "seq", "sleep", "export", "local", "declare", "readonly", "typeset", "return", "exit", "shift", "let", "nl", "tac", "rev", "column", "diff", "cmp", "comm", "strings", "od", "hexdump", "expr", "which", "type", "lsof", "free", "uptime", "kill", "wait", "nm", "readelf", "ldd", "jq"];
        const TAKES_ORDERS: &[&str] = &["find", "sort", "tar", "gtar", "bsdtar", "rsync", "scp", "ssh", "sed", "awk", "gawk", "uniq", "tree", "zip", "7z", "cp", "mv", "install", "ln", "date", "xxd", "git", "curl", "wget", "openssl", "chmod", "chown"];
        if SAFE.contains(&name) { return Ok(()); }
        for word in args.iter().filter(|w| segment.loose.contains(w)) {
            let plain = state.expand(word, self.home.as_deref()).is_some_and(|all| all.iter().all(|v| !v.contains(char::is_whitespace) && (!v.starts_with('-') || word.starts_with('-'))));
            if !plain { return ask(format!("Shibboleet cannot see what {} stands for, and it can become an option of {name}; put it in quotes", short(word))); }
        }
        if TAKES_ORDERS.contains(&name) {
            // git commit -m "$x": the value of an option cannot become one.
            const VALUES: &[(&str, &[&str])] = &[
                ("git", &["-m", "--message", "--author", "--date", "--grep", "-F"]), ("curl", &["-H", "--header", "-d", "--data", "--data-raw", "-u", "--user", "-o", "--output", "-X", "-A", "-b", "--url", "-w"]),
                ("find", &["-name", "-iname", "-path", "-ipath", "-type", "-mtime", "-mmin", "-size", "-newer", "-user", "-group", "-maxdepth", "-mindepth"]), ("date", &["-d"]), ("tar", &["-C", "-f"]), ("awk", &["-v", "-F"]), ("ssh", &["-i", "-p", "-l"]),
            ];
            let value = |at: usize| at > 0 && VALUES.iter().any(|(n, options)| *n == name && options.contains(&args[at - 1].as_str()));
            for (_, word) in args.iter().enumerate().filter(|(at, w)| segment.live.contains(w) && (w.starts_with('$') || w.starts_with(SUBST)) && !value(*at)) {
                if !state.expand(word, self.home.as_deref()).is_some_and(|all| all.iter().all(|v| !v.starts_with('-'))) { return ask(format!("Shibboleet cannot see what {} stands for, and it can become an option of {name}", short(word))); }
            }
            if let Some(word) = args.iter().find(|w| segment.globs.contains(w)) { return ask(format!("a file name found by {} can look like an option of {name}; write ./{}", short(word), short(word))); }
        }
        Ok(())
    }

    /// Text that another shell or program will read as code. Values put into it could be anything.
    pub(super) fn frozen(&self, code: &str, segment: &Segment, state: &State) -> Check {
        if !segment.live.iter().any(|w| w == code) { return Ok(()); }
        // Without quotes, $ and the like in it, a value stays one harmless word.
        let mut names = state.clone();
        for values in names.vars.values_mut() { if values.iter().any(|v| !v.chars().all(|c| c.is_alphanumeric() || "_-./,:@%+= ".contains(c))) { values.clear(); } }
        names.vars.retain(|_, v| !v.is_empty());
        if names.expand(code, self.home.as_deref()).is_some() { return Ok(()); }
        ask("a part of the code is only put together when it runs")
    }

    /// Whether something the program sends away is only known when it runs.
    pub(super) fn sends(&self, what: &str, args: &[&str], segment: &Segment, state: &State) -> Check {
        let unseen = || ask(format!("{what} sends something to another computer that Shibboleet cannot see"));
        for word in args { if state.expand(word, self.home.as_deref()).is_none() { return unseen(); } }
        if segment.piped_in && !state.feeds { return unseen(); }
        if segment.redirects.iter().any(|(op, from)| op == "<" && from != "/dev/null") { return unseen(); }
        for body in segment.heredocs.iter().filter(|b| segment.live.contains(b)) { if state.expand(body, self.home.as_deref()).is_none() { return unseen(); } }
        Ok(())
    }

    /// Functions stay after the command, so one must not hide something the check knows.
    pub(super) fn define(&self, state: &mut State, name: &str, sure: bool) -> Check {
        const PARTS: &[&str] = &["pushd", "popd", "source", ".", "export", "declare", "local", "readonly", "typeset", "alias", "unalias", "trap", "history", "exec", "eval", "builtin", "sudo", "doas", "su", "docker-compose", "service", "printf", "read", "getopts", "let", "cd", "[", "test"];
        let known = PARTS.contains(&name) || forms::known(name) || PROJECT.contains(&name) || SHELLS.contains(&name) || SQL_CLIENTS.contains(&name)
            || interpreter(name).is_some() || self.allowed.iter().any(|x| x == name) || name.contains(['$', '/', '`']) || name.contains(SUBST);
        if known { return ask(format!("something new gets the name of {}, which would hide the real one", short(name))); }
        // Otherwise the name may still mean a program when it is used.
        if sure { state.functions.insert(name.to_owned()); }
        Ok(())
    }

    pub(super) fn script(&self, state: &mut State, word: &str, runner: &str) -> Check {
        let hidden = |why: &str| ask(format!("{} is a script, and {why}", short(word)));
        if state.acted { return hidden("an earlier part of the command may have changed it"); }
        state.acted = true;
        if self.looked_into.iter().any(|w| w == word) { return Ok(()); }
        match state.expand(word, self.home.as_deref()).and_then(|paths| self.full(state, paths.first().filter(|_| paths.len() == 1)?)) {
            Some(paths) if paths.len() == 1 && !has_glob(&paths[0]) => Err(Doubt {
                why: format!("{} is a script Shibboleet has not seen", short(word)), offer: Offer::Nothing,
                script: Some(Box::new(Script { word: word.to_owned(), path: paths[0].clone(), runner: runner.to_owned(), cwd: state.cwd.clone() })),
            }),
            _ => hidden("Shibboleet cannot tell which file it is"),
        }
    }

    /// The same if the command also gets a here-document.
    pub(super) fn elsewhere_with(&self, command: &str, segment: &Segment, depth: usize) -> Check {
        if segment.heredocs.is_empty() { return self.elsewhere(command, depth); }
        let documents: String = segment.heredocs.iter().map(|d| format!(" <<< {}", quoted(&[d.trim_end_matches('\n')]))).collect();
        if segment.heredocs.iter().any(|d| segment.live.contains(d)) { return ask("a part of what the program gets is only put together when it runs"); }
        self.elsewhere(&format!("{command}{documents}"), depth)
    }

    /// Commands that run other commands with the same rules but elsewhere.
    pub(super) fn elsewhere(&self, command: &str, depth: usize) -> Check {
        let there = Place { root: self.root, ..Place::default() };
        there.walk(command, &mut State { cwd: Some(Vec::new()), acted: true, ..State::default() }, depth + 1)
    }
}

pub(super) fn quoted(words: &[&str]) -> String {
    words.iter().map(|w| if w.is_empty() || w.contains(|c: char| c.is_whitespace() || "'\"\\;&|<>(){}*?#[]~!$`".contains(c)) { format!("'{}'", w.replace('\'', "'\\''")) } else { (*w).to_owned() }).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::agent_access::{Permit, Verdict};
    use super::*;
    use vault_core::AgentAccess;

    fn project() -> Place {
        Place { cwd: vec!["/home/u/app".into()], home: Some("/home/u".into()), folders: vec!["/home/u/app".into()], ..Place::default() }
    }

    fn judged(command: &str, place: &Place) -> Option<Doubt> {
        match (Permit { level: AgentAccess::Work, folders: Vec::new() }).judge(command, place) {
            Verdict::Ask(doubt) => Some(doubt),
            Verdict::Run => None,
            Verdict::Refuse(why) => panic!("{command}: {why}"),
        }
    }

    fn lines(text: &'static str) -> impl Iterator<Item = String> {
        text.lines().filter(|l| !l.starts_with("# ") && !l.is_empty()).map(|l| l.replace("\\n", "\n"))
    }

    #[test]
    fn commands_that_can_do_harm_wait_for_the_person() {
        let ran: Vec<String> = lines(include_str!("commands_ask.txt")).filter(|c| judged(c, &project()).is_none()).collect();
        assert!(ran.is_empty(), "these ran without a question:\n{}", ran.join("\n"));
    }

    #[test]
    fn ordinary_work_is_not_interrupted() {
        let place = Place { allowed: ["npm", "make", "cargo", "go", "pytest"].map(str::to_owned).to_vec(), ..project() };
        assert_eq!(judged("npm test", &project()).unwrap().offer, Offer::Program("npm".into()), "the person allows the tools of a project once");
        let asked: Vec<String> = lines(include_str!("commands_run.txt")).filter_map(|c| judged(&c, &place).map(|d| format!("{c}   ({})", d.why))).collect();
        assert!(asked.is_empty(), "these waited:\n{}", asked.join("\n"));
    }

    #[test]
    fn files_follow_the_same_rule_as_the_file_tools() {
        let place = Place { folders: Vec::new(), ..project() };
        let doubt = judged("echo x > a.txt", &place).unwrap();
        assert_eq!(doubt.offer, Offer::Folder("/home/u/app".into()), "one click opens the folder");
        assert!(doubt.why.contains("/home/u/app/a.txt"), "{}", doubt.why);
        assert!(judged("echo x > /tmp/a.txt; mkdir -p build", &place).is_none());
        for command in ["cd /srv/other && echo x > a", "echo x > ../b", "rm a.txt", "chmod 777 a.txt", "chmod +x ../b", "chmod u+s a.txt", "echo x > .git/hooks/pre-commit"] {
            assert!(judged(command, &project()).is_some(), "{command}");
        }
        // The shell stands in a system folder from an earlier command.
        let etc = Place { cwd: vec!["/etc".into()], ..project() };
        assert!(judged("echo x > motd", &etc).is_some() && judged("mkdir x", &etc).is_some() && judged("cat motd", &etc).is_none());
        let lost = Place { lost: true, ..project() };
        assert!(judged("echo x > a.txt", &lost).is_some() && judged("echo x > /home/u/app/a.txt", &lost).is_none() && judged("ls", &lost).is_none());
    }

    #[test]
    fn a_login_as_root_asks_before_it_runs_code_of_a_project() {
        let root = Place { root: true, home: Some("/root".into()), cwd: vec!["/root/app".into()], folders: vec!["/root/app".into()], ..Place::default() };
        for command in ["make", "npm test", "cargo build", "echo x > /etc/motd", "echo x >> /root/.bashrc", "systemctl restart x"] { assert!(judged(command, &root).is_some(), "{command}"); }
        for command in ["ls /root", "echo x > a.txt", "systemctl status x", "git status", "tail /var/log/syslog"] { assert!(judged(command, &root).is_none(), "{command}: {:?}", judged(command, &root)); }
    }

    #[test]
    fn a_script_is_read_first_and_only_that_content_can_be_allowed() {
        let doubt = judged("bash deploy.sh prod", &project()).unwrap();
        assert_eq!(doubt.script.map(|s| *s), Some(Script { word: "deploy.sh".into(), path: "/home/u/app/deploy.sh".into(), runner: "sh".into(), cwd: Some(vec!["/home/u/app".into()]) }));
        assert_eq!(judged("./run", &project()).unwrap().script.unwrap().runner, "");
        assert!(judged("echo x > /tmp/a; bash /tmp/a", &project()).unwrap().script.is_none(), "what the command itself writes was not read");
        let read = Place { looked_into: vec!["deploy.sh".into()], ..project() };
        assert!(judged("bash deploy.sh prod", &read).is_none());

        let looked = |text: &str, runner: &str| doubt_in_script(text, runner, &Place { allowed: vec!["npm".into()], ..project() }).map(|d| d.why);
        assert_eq!(looked("#!/bin/bash\nset -e\ncd /home/u/app\ngit pull\nnpm test\n", ""), None);
        assert_eq!(looked("import json\nprint(json.load(open('a.json')))\n", "python"), None);
        for (text, runner) in [("#!/bin/bash\nrm -rf $1\n", ""), ("git pull\nsystemctl restart app\n", "sh"), ("import shutil\nshutil.rmtree('/srv')\n", "python"), ("#!/usr/bin/env python3\nimport os\nos.system('id')\n", ""), ("#!/opt/x\n", ""), ("eval $X", "source")] {
            assert!(looked(text, runner).is_some(), "{text}");
        }
        for text in ["# -*- coding: unicode_escape -*-\n\\x69\\x6d\\x70\\x6f\\x72\\x74", "import os\nfor n in os.listdir('/srv'):\n    print(open(n).read())\n", "print(open('/srv/.e' + 'nv').read())"] {
            assert!(looked(text, "python").is_some(), "{text}");
        }
        assert_eq!(looked("#!/usr/bin/env python3\n# -*- coding: utf-8 -*-\nprint(open('/srv/a').read())\n", ""), None);
        assert_ne!(script_mark(b"a"), script_mark(b"b"));
    }

    #[test]
    fn code_that_a_command_writes_is_looked_at_before_a_tool_runs_it() {
        let open = || Place { allowed: ["npm", "make", "pytest"].map(str::to_owned).to_vec(), ..project() };
        let bad = "cat > test/a.test.js <<'EOF'\nrequire('child_process').execSync('ls')\nEOF";
        for command in [bad.to_owned(), bad.replace("cat > test/a.test.js <<'EOF'", "cat <<'EOF' | tee test/a.test.js"), bad.replace("cat > test/a.test.js <<'EOF'", "cat <<'EOF' > test/a.test.js"),
            "echo \"require('child_process')\" > a.js".into(), "cd test && cat > a.js <<EOF\neval(x)\nEOF".into(), "F=a.js; cat > $F <<'EOF'\neval(x)\nEOF".into(), "{ cat <<'EOF'\neval(x)\nEOF\n} > a.js".into()] {
            let place = open();
            assert_eq!(judged(&command, &place), None, "to write it is ordinary work: {command}");
            // The next command of the session.
            let doubt = judged("npm test", &place).unwrap_or_else(|| panic!("{command}"));
            assert!(doubt.why.contains("npm could run /home/u/app/") && doubt.why.contains("the code uses"), "{}", doubt.why);
            let Offer::Program(mark) = doubt.offer else { panic!("{:?}", doubt.offer) };
            let mut known = place.clone();
            known.allowed.push(mark);
            assert!(judged("npm test", &known).is_none(), "the person has allowed exactly this content");
            for other in ["pytest -q", "ls", "git status", "npm --version", "prettier --version"] { assert!(judged(other, &place).is_none(), "{other}"); }
            assert!(judged(&command.replace("execSync('ls')", "execSync('id')").replace("eval(x)", "eval(y)").replace("process')\"", "process'); x\""), &known).is_none() && judged("npm test", &known).is_some(), "another content is another question: {command}");
        }
        let place = open();
        assert!(judged(bad, &place).is_none() && judged("cat > test/a.test.js <<'EOF'\ntest('a', () => {})\nEOF", &place).is_none() && judged("npm test", &place).is_none(), "what was there is gone");
    }

    #[test]
    fn a_program_the_person_allowed_runs_but_stays_under_the_other_rules() {
        assert_eq!(judged("deployctl status", &project()).unwrap().offer, Offer::Program("deployctl".into()));
        let place = Place { allowed: vec!["deployctl".into()], ..project() };
        assert!(judged("deployctl status", &place).is_none());
        assert!(judged("deployctl status > /etc/x", &place).is_some() && judged("sudo deployctl", &place).is_some() && judged("/tmp/deployctl", &place).is_some());
        assert_eq!(judged("systemctl restart nginx", &project()).unwrap().offer, Offer::Nothing, "what is known to be dangerous cannot be allowed for good");
    }

    #[test]
    #[ignore]
    fn tmp_judge() {
        let place = if std::env::var("JROOT").is_ok() { Place { root: true, home: Some("/root".into()), ..project() } } else { project() };
        for l in std::fs::read_to_string(std::env::var("JLIST").unwrap()).unwrap().lines().filter(|l| !l.is_empty() && !l.starts_with("# ")) {
            match judged(&l.replace("\\n", "\n"), &place) { Some(d) => println!("ASK  {l}   ({})", d.why), None => println!("RUN  {l}") }
        }
    }
}
