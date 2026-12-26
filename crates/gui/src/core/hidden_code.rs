//! Code that is not what it looks like.
//!
//! The other checks read code as text. That is worth nothing if the interpreter
//! reads it in another way (`# coding: unicode_escape`), if the name of a file is
//! only put together when the code runs ('.e' + 'nv'), or if the code writes a text
//! nobody has seen. Here such code waits for the person.
//!
//! The code comes from [`bare_code`]: comments are gone, and a string is `""`, or
//! `"?"` if it holds escapes. An f-string or a template keeps its content.

use super::ordinary::bare_code;

/// Encodings in which ASCII letters are just themselves.
const PLAIN_ENCODINGS: &[&str] = &["utf-8", "utf8", "ascii", "us-ascii", "latin-1", "latin1", "iso-latin-1", "iso-8859-1", "iso-8859-5", "iso-8859-15", "cp1251", "windows-1251", "cp1252", "windows-1252", "koi8-r", "binary"];

fn is_ident(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// Where this word stands on its own.
fn words<'a>(code: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    code.match_indices(word).map(|(at, _)| at).filter(move |at| !code[..*at].ends_with(is_ident) && !code[at + word.len()..].starts_with(is_ident))
}

fn uses(code: &str, word: &str) -> bool { words(code, word).next().is_some() }

/// Whether the interpreter takes the text for something else than it is.
pub(super) fn reads_otherwise(language: &str, code: &str) -> Option<String> {
    if !matches!(language, "python" | "ruby") { return None; }
    let text = code.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    for line in text.split('\n').take(2) {
        let Some(comment) = line.trim_start_matches([' ', '\t', '\u{c}']).strip_prefix('#') else { continue };
        let lower = comment.to_ascii_lowercase();
        for (at, _) in lower.match_indices("coding") {
            let Some(rest) = lower[at + 6..].strip_prefix([':', '=']) else { continue };
            let name: String = rest.trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c)).map(|c| if c == '_' { '-' } else { c }).collect();
            let plain = PLAIN_ENCODINGS.contains(&name.as_str()) || ["utf-8-", "latin-1-"].iter().any(|p| name.starts_with(p));
            if !plain && !name.is_empty() { return Some(format!("the code is written in the encoding {name}, so it does something else than Shibboleet can read")); }
        }
    }
    // Outside of strings a backslash only joins lines.
    let bare = bare_code(language, &text);
    let odd = language == "python" && bare.match_indices('\\').any(|(at, _)| !bare[at + 1..].is_empty() && !bare[at + 1..].starts_with('\n'));
    odd.then(|| "the code is written in escapes, and Shibboleet cannot read it".into())
}

/// The text up to the bracket that closes the one before it.
fn inside(code: &str) -> &str {
    let (mut deep, mut quoted) = (0usize, false);
    for (at, c) in code.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' | '{' => deep += 1,
            ')' | ']' | '}' if deep == 0 => return &code[..at],
            ')' | ']' | '}' => deep -= 1,
            _ => {}
        }
    }
    code
}

fn first_argument(code: &str) -> &str {
    let all = inside(code);
    let (mut deep, mut quoted) = (0i32, false);
    for (at, c) in all.char_indices() {
        match c {
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' | '{' => deep += 1,
            ')' | ']' | '}' => deep -= 1,
            ',' if deep == 0 => return all[..at].trim(),
            _ => {}
        }
    }
    all.trim()
}

/// One string that says everything itself.
fn is_text(value: &str) -> bool {
    value.len() >= 2 && value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).is_some_and(|inner| !inner.contains(['"', '?', '$', '{', '}']))
}

/// The argument of the command with this number: the words of a command are checked on their own.
fn is_argument(language: &str, value: &str) -> bool {
    let list = match language { "python" => "sys.argv[", "php" => "$argv[", _ => "process.argv[" };
    value.strip_prefix(list).and_then(|v| v.strip_suffix(']')).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn is_named(language: &str, value: &str) -> bool {
    let value = value.trim();
    if is_text(value) || is_argument(language, value) || !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) { return true; }
    let wrapped = |name: &str| value.strip_prefix(name).filter(|rest| inside(rest).len() + 1 == rest.len()).map(inside);
    language == "python" && ["pathlib.Path(", "Path(", "os.path.expanduser("].iter().find_map(|n| wrapped(n)).is_some_and(|inner| is_named(language, inner))
}

/// Whether the code reads a file without naming it, or hides what it has read.
pub(super) fn reads_unseen(language: &str, code: &str) -> Option<String> {
    const UNNAMED: &str = "the code reads a file whose name Shibboleet cannot see; write the full name where the file is opened";
    let bare = bare_code(language, code);
    let readers: &[&str] = match language {
        "python" => &["open", "read_text", "read_bytes"],
        "node" | "nodejs" => &["readFileSync"],
        "php" => &["file_get_contents", "file"],
        // Both read the files in this list, and the list can be changed.
        "perl" | "ruby" => {
            let list = uses(&bare, "ARGV") || uses(&bare, "ARGF") || language == "ruby" && (bare.contains("$*") || bare.contains("$<"));
            return list.then(|| UNNAMED.into());
        }
        _ => return None,
    };
    if language == "php" && code.to_ascii_lowercase().contains("php://filter") { return Some("the code changes what it reads before it shows it".into()); }
    // argparse can read files itself: an argument @x stands for what is in x.
    if language == "python" && (code.contains("fromfile") || bare.replace(char::is_whitespace, "").contains("ArgumentParser(**")) { return Some(UNNAMED.into()); }
    let (mut reads, mut arguments) = (false, 0);
    for (reader, at) in readers.iter().flat_map(|r| words(&bare, r).map(move |at| (*r, at))) {
        let (before, after) = (bare[..at].trim_end(), bare[at + reader.len()..].trim_start());
        let Some(rest) = after.strip_prefix('(') else {
            let line = bare[..at].rsplit(['\n', ';']).next().unwrap_or_default().trim_start();
            // PHP takes it for the name of something else.
            if language == "php" || language == "python" && (line.starts_with("import ") || line.starts_with("from ")) { continue; }
            return Some(UNNAMED.into());
        };
        reads = true;
        let of = before.strip_suffix('.').filter(|_| language == "python").map(str::trim_end);
        let file = match of {
            // Path("x").read_text(): the name is in front of it.
            Some(object) => {
                let from = ["pathlib.Path(", "Path("].iter().filter_map(|n| object.rfind(n)).min();
                match from.map(|from| &object[from..]) { Some(path) => path, None => return Some(UNNAMED.into()) }
            }
            None => first_argument(rest),
        };
        if !is_named(language, file) { return Some(UNNAMED.into()); }
        if file.contains("argv") { arguments += 1; }
    }
    if arguments > 0 && code.matches("argv").count() != arguments { return Some(UNNAMED.into()); }
    if !reads { return None; }
    let turns: &[&str] = match language {
        "python" => &["b64encode", "urlsafe_b64encode", "standard_b64encode", "b32encode", "b16encode", "b85encode", "a85encode", "hexlify", "hex", "ord", "translate", "compress"],
        "php" => &["base64_encode", "bin2hex", "strrev", "str_rot13", "ord", "convert_uuencode"],
        _ => &["charCodeAt", "codePointAt", "btoa", "reverse"],
    };
    let lower = code.to_ascii_lowercase();
    let named = ["'hex'", "\"hex\"", "base64'", "base64\"", "base64url", "rot13", "rot_13"].iter().any(|n| lower.contains(n)) && language != "php";
    let found = turns.iter().find(|t| uses(&bare, t)).copied().or(named.then_some("another encoding")).or(bare.replace(' ', "").contains("::-1").then_some("the reverse order"));
    found.map(|how| format!("the code shows a file in a form in which Shibboleet cannot find passwords ({how})"))
}

fn has_escapes(code: &str) -> bool {
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.next().is_some_and(|c| matches!(c, 'x' | 'u' | 'U' | 'N' | 'o') || c.is_ascii_digit()) { return true; }
    }
    false
}

/// Whether the code makes a text that cannot be read in it. That matters when the text goes into a file.
pub(super) fn makes_unseen(language: &str, code: &str) -> Option<String> {
    const MAKES: &[&str] = &[
        "chr", "fromhex", "b64decode", "urlsafe_b64decode", "standard_b64decode", "b32decode", "b16decode", "b85decode", "a85decode", "unhexlify", "decompress", "bytes", "bytearray", "to_bytes", "translate",
        "fromCharCode", "fromCodePoint", "atob", "base64_decode", "hex2bin", "pack", "unpack1", "strrev", "str_rot13", "decode64", "reverse",
    ];
    let bare = bare_code(language, code);
    let dense = bare.replace(char::is_whitespace, "");
    let lower = code.to_ascii_lowercase();
    let hidden = MAKES.iter().any(|m| uses(&bare, m))
        || has_escapes(code)
        || ["\"\"+\"\"", "\"\".\"\"", "\"\"<<\"\"", "::-1"].iter().any(|j| dense.contains(j))
        || dense.match_indices('^').any(|(at, _)| dense[..at].ends_with(|c: char| is_ident(c) || c == ')' || c == ']' || c == '"'))
        || ["'hex'", "\"hex\"", "'base64'", "\"base64\"", "rot13", "rot_13", "unicode_escape"].iter().any(|n| lower.contains(n));
    hidden.then(|| "the code writes a text into a file that Shibboleet cannot read here; write the text as it is".into())
}

/// The same for the small programs of the shell.
pub(super) fn shell_makes_unseen(name: &str, args: &[String]) -> Option<String> {
    let short = |letters: &[char]| args.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(letters));
    let hidden = match name {
        "base64" | "base32" | "basenc" => short(&['d', 'D']) || args.iter().any(|a| a.starts_with("--d")),
        "openssl" => args.first().is_some_and(|a| matches!(a.as_str(), "base64" | "enc")) && args.iter().any(|a| a == "-d"),
        "xxd" => args.iter().any(|a| a.starts_with("-r") || a.starts_with("-p") && a.contains('r')),
        "printf" => args.iter().any(|a| has_escapes(a)),
        "echo" => short(&['e']) && args.iter().any(|a| has_escapes(a)),
        "awk" | "gawk" | "mawk" | "nawk" | "original-awk" => args.iter().any(|a| has_escapes(a) || a.contains("%c")),
        _ => false,
    };
    hidden.then(|| format!("{name} writes a text into a file that Shibboleet cannot read here"))
}

/// Whether an awk program reads a file without naming it. `code` has a `"` for every string.
pub(super) fn awk_reads_unseen(program: &str, code: &str) -> Option<String> {
    let unnamed = uses(code, "ARGV") || uses(code, "ARGC") || words(code, "getline").any(|at| {
        let rest = code[at + 7..].split([';', '\n', '}']).next().unwrap_or_default();
        let Some((_, file)) = rest.split_once('<') else { return false };
        let after = file.trim_start().strip_prefix('"').map(str::trim_start);
        program.contains('\\') || !after.is_some_and(|a| a.is_empty() || a.starts_with([')', '>', '=', '!', '&', '|', '?']))
    });
    unnamed.then(|| "the awk program reads a file whose name Shibboleet cannot see".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_that_is_decoded_before_it_runs_waits() {
        for code in [
            "# -*- coding: unicode_escape -*-\n\\x69\\x6d", "#!/usr/bin/python3\n# vim: set fileencoding=raw_unicode_escape :\nprint(1)", "# coding: utf-7\n+AGk-", "\n# coding=unicode-escape\n",
            "\u{feff}# coding: rot13\n", "# x\r# coding: unicode_escape\r\\x69", "\u{c}# coding:\tunicode_escape", "print(1)\n\\x69\\x6d",
        ] { assert!(reads_otherwise("python", code).is_some(), "{code:?}"); }
        for code in ["# -*- coding: utf-8 -*-\nprint(1)", "# coding: cp1251\nprint(1)", "# vim: set fileencoding=UTF_8 :\n", "x = 1 + \\\n    2\n", "x = 1 + \\\r\n    2\r\n", "print('\\x41')", "# about coding: styles of the project\nprint(1)\n".trim_start_matches("# about coding: styles of the project\n"), "x = 1\ny = 2\n# coding: rot13\n"] {
            assert_eq!(reads_otherwise("python", code), None, "{code:?}");
        }
    }

    #[test]
    fn a_file_has_to_be_named_where_it_is_opened() {
        let bad = [
            ("python", "open('/srv/.e'+'nv').read()"), ("python", "open('/srv/.e' 'nv').read()"), ("python", "open('/srv/\\x2eenv').read()"), ("python", "open(f'/srv/.{x}nv').read()"), ("python", "open(p).read()"), ("python", "open(file='a'+'b')"), ("python", "open(*['a'+'b'])"),
            ("python", "map(open, names)"), ("python", "(Path('/srv')/('.e'+'nv')).read_text()"), ("python", "Path('/srv', '.e'+'nv').read_text()"), ("python", "Path('/srv').joinpath('.e'+'nv').read_text()"), ("python", "Path('/srv').parent.read_text()"), ("python", "p.read_bytes()"), ("python", "p.open().read()"),
            ("python", "sys.argv[1]='.e'+'nv'; open(sys.argv[1])"), ("python", "for sys.argv[1] in ['.e'+'nv']: open(sys.argv[1])"), ("python", "print(Path('a')); q.read_text()"),
            ("python", "argparse.ArgumentParser(fromfile_prefix_chars='@').parse_args(['@'+x])"), ("python", "argparse.ArgumentParser(**{'fromfi'+'le_prefix_chars':'@'})"),
            ("node", "fs.readFileSync('.e'+'nv')"), ("node", "fs.readFileSync(`.${x}`)"), ("node", "const r=fs.readFileSync; r(x)"), ("php", "file_get_contents('.e'.'nv')"), ("php", "file_get_contents(\"\\x2eenv\")"), ("php", "file(\"/srv/$x\")"), ("php", "file_get_contents('php://filter/convert.base64-encode/resource=x')"),
            ("perl", "@ARGV=('a'.'b'); print <>"), ("ruby", "ARGV << 'a'+'b'; puts gets"), ("ruby", "$* << 'a'+'b'; puts gets"),
        ];
        for (language, code) in bad { assert!(reads_unseen(language, code).is_some(), "{language}: {code}"); }
        let good = [
            ("python", "json.load(open('/etc/x.json'))"), ("python", "open('/etc/x', 'rb').read()"), ("python", "open(sys.argv[1]).read()"), ("python", "from pathlib import Path; print(Path('/etc/x').read_text())"), ("python", "open(Path('/etc/x'))"), ("python", "open(0).read()"), ("python", "print(open('a').read(), open('b').read())"),
            ("python", "print(os.listdir('/srv'))"), ("python", "print('open the door')"), ("python", "argparse.ArgumentParser(description='x').parse_args()"), ("node", "JSON.parse(require('fs').readFileSync('package.json','utf8'))"), ("node", "fs.readFileSync(0,'utf8')"), ("php", "json_decode(file_get_contents('composer.json'))"), ("php", "file(\"/etc/hosts\")"), ("perl", "print if /x/"),
        ];
        for (language, code) in good { assert_eq!(reads_unseen(language, code), None, "{language}: {code}"); }
    }

    #[test]
    fn a_file_is_shown_as_it_is() {
        for (language, code) in [("python", "base64.b64encode(open('a','rb').read())"), ("python", "open('a','rb').read().hex()"), ("python", "open('a').read()[::-1]"), ("python", "[ord(c) for c in open('a').read()]"), ("node", "fs.readFileSync('a').toString('base64')"), ("php", "bin2hex(file_get_contents('a'))")] {
            assert!(reads_unseen(language, code).is_some(), "{code}");
        }
        for (language, code) in [("python", "base64.b64encode(b'x')"), ("python", "hashlib.sha256(open('a','rb').read()).hexdigest()"), ("python", "base64.b64decode(open('a').read())")] {
            assert_eq!(reads_unseen(language, code), None, "{code}");
        }
    }

    #[test]
    fn awk_names_its_files() {
        for (program, code) in [("getline l < f", "getline l < f"), ("getline < \"a\" \"b\"", "getline < \" \""), ("getline < \"\\x2e\"", "getline < \""), ("ARGV[1]=\"a\"", "ARGV[1]=\"")] { assert!(awk_reads_unseen(program, code).is_some(), "{program}"); }
        for (program, code) in [("getline l < \"/etc/x\"", "getline l < \""), ("while((getline l < \"x\")>0) print l", "while((getline l < \")>0) print l"), ("{print $1}", "{print $1}"), ("{getline; print}", "{getline; print}")] { assert_eq!(awk_reads_unseen(program, code), None, "{program}"); }
    }
}
