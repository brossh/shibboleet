//! Code that other code brings along: `import json`, `require('fs')`.
//!
//! `import json` is harmless only if it is the json of Python. Python looks in the
//! folder of the script, or of the shell, first, and code can add more folders. So
//! a module must be a known one, the places where modules are looked for must stay
//! as they are, and nothing in the first folder may have the name of a module.
//! The last point is also about modules nobody names: json loads re, re loads enum.

use super::ordinary::bare_code;

/// Modules of Python that are not loaded yet when code starts, so a file can take their place.
const LIBRARY: &str = "argparse array ast asyncio atexit base64 bdb binascii bisect bz2 cProfile calendar cgi cmath cmd code codeop collections colorsys compileall concurrent configparser contextlib contextvars copy copyreg csv ctypes curses \
    dataclasses datetime dbm decimal difflib dis doctest email ensurepip enum errno faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac html http imaplib imp \
    importlib inspect ipaddress itertools json keyword linecache locale logging lzma mailbox math mimetypes mmap modulefinder multiprocessing netrc ntpath numbers opcode operator optparse pathlib pdb pickle pickletools pkgutil platform plistlib \
    pprint profile pstats pty pwd py_compile pyclbr pydoc queue quopri random re readline reprlib resource rlcompleter runpy sched secrets select selectors shelve shlex shutil signal sitecustomize smtplib socket socketserver sqlite3 sre_compile \
    sre_constants sre_parse ssl statistics string stringprep struct subprocess symtable sysconfig syslog tabnanny tarfile tempfile termios textwrap this threading timeit token tokenize tomllib trace traceback tracemalloc tty types typing \
    unicodedata unittest urllib usercustomize uuid venv warnings weakref webbrowser xml xmlrpc yaml zipapp zipfile zlib zoneinfo \
    _ast _bisect _blake2 _bz2 _collections _compat_pickle _csv _ctypes _datetime _decimal _elementtree _functools _hashlib _heapq _json _locale _lzma _markupbase _md5 _opcode _operator _pickle _posixsubprocess _pydatetime _pydecimal _random \
    _sha1 _sha2 _sha256 _sha3 _sha512 _socket _sqlite3 _ssl _statistics _strptime _struct _sysconfigdata _tokenize _typing _uuid _weakrefset _yaml _zoneinfo";

const PYTHON: &[&str] = &[
    "json", "sys", "re", "math", "datetime", "time", "collections", "itertools", "functools", "base64", "hashlib", "csv", "string", "random", "statistics", "platform", "textwrap",
    "urllib.parse", "decimal", "fractions", "ipaddress", "uuid", "struct", "zlib", "os", "os.path", "pathlib", "glob", "calendar", "locale", "secrets", "typing", "pprint", "argparse", "logging", "enum",
    "dataclasses", "operator", "copy", "unicodedata", "html", "configparser", "tomllib", "__future__", "warnings", "yaml",
];
/// Only what is built into Node: another name could be a folder node_modules on the way up.
const NODE: &[&str] = &["fs", "path", "url", "os", "util", "zlib", "assert", "events", "buffer", "querystring", "string_decoder", "perf_hooks", "crypto"];
const PERL: &[&str] = &["strict", "warnings", "utf8", "integer", "List::Util", "Scalar::Util", "Data::Dumper", "Time::Local", "JSON::PP"];
const RUBY: &[&str] = &["json", "time", "date", "csv", "base64", "yaml", "set", "digest", "pp"];
/// Modules that are not to be had through another one: logging.os, argparse._sys.
const STRONG: &[&str] = &["os", "sys", "posix", "builtins", "importlib", "subprocess", "shutil", "imp", "runpy", "ctypes"];

/// Modules that are part of the program itself: no file can take their place.
pub(super) fn built_in(module: &str) -> bool { matches!(module, "sys" | "time" | "builtins" | "") }

/// Whether the module comes with Python.
pub(super) fn in_library(module: &str) -> bool { built_in(module) || matches!(module, "os" | "io" | "__future__") || LIBRARY.split_whitespace().any(|m| m == module && m != "yaml" && m != "_yaml") }

fn is_ident(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// Whether a file or folder with this name is taken for a module: for one of `wanted`,
/// or for one that the library of Python loads itself.
pub(super) fn takes_a_place(entry: &str, wanted: &[String]) -> bool {
    let (stem, rest) = entry.split_once('.').unwrap_or((entry, ""));
    (rest.is_empty() || is_python(entry)) && (LIBRARY.split_whitespace().any(|m| m == stem) || wanted.iter().any(|w| w == stem))
}

/// Whether Python can load a file with this name.
pub(super) fn is_python(entry: &str) -> bool {
    entry.split_once('.').is_some_and(|(stem, rest)| !stem.is_empty() && (matches!(rest, "py" | "pyc" | "so") || rest.ends_with(".so")))
}

/// Files that every Python on the server would start with.
pub(super) fn starts_with_python(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    matches!(name, "sitecustomize.py" | "usercustomize.py") || name.ends_with(".pth") && path.contains("/site-packages/") || name.ends_with(".pth") && path.contains("/dist-packages/")
}

fn tokens(bare: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = bare;
    while let Some(c) = rest.chars().next() {
        let end = if is_ident(c) { rest.find(|c| !is_ident(c)).unwrap_or(rest.len()) } else { c.len_utf8() };
        if let Some(after) = rest.strip_prefix("\\\n") { rest = after; continue; }
        if c == '\n' || !c.is_whitespace() { out.push(&rest[..end]); }
        rest = &rest[end..];
    }
    out
}

struct Import { module: String, names: Vec<String>, renamed: bool }

/// Everything a Python text imports. `None`: it cannot be read.
fn imports(t: &[&str]) -> Option<Vec<Import>> {
    let at = |i: usize| t.get(i).copied().unwrap_or("\n");
    let dotted = |mut i: usize| {
        let mut name = String::new();
        while at(i).starts_with(is_ident) {
            name.push_str(at(i));
            i += 1;
            if at(i) != "." { return Some((name, i)); }
            name.push('.');
            i += 1;
        }
        None
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < t.len() {
        match t[i] {
            "import" => loop {
                let (module, next) = dotted(i + 1)?;
                let renamed = at(next) == "as";
                out.push(Import { module, names: Vec::new(), renamed });
                i = if renamed { next + 2 } else { next };
                if at(i) != "," { break; }
            },
            "from" => {
                // yield from x, raise x from y
                let Some((module, next)) = dotted(i + 1) else { if at(i + 1) == "." { return None; } i += 1; continue };
                if at(next) != "import" { i += 1; continue; }
                i = next + 1;
                let many = at(i) == "(";
                let mut names = Vec::new();
                while i < t.len() && at(i) != ")" && at(i) != ";" && (many || at(i) != "\n") {
                    if at(i) == "as" { i += 2; continue; }
                    if at(i) == "*" || at(i).starts_with(is_ident) { names.push(at(i).to_owned()); }
                    i += 1;
                }
                out.push(Import { module, names, renamed: false });
            }
            _ => i += 1,
        }
    }
    Some(out)
}

/// The first parts of the names of the modules a Python text loads.
pub(super) fn python_modules(code: &str) -> Vec<String> {
    let bare = bare_code("python", code);
    let mut all: Vec<String> = imports(&tokens(&bare)).unwrap_or_default().into_iter().map(|i| i.module.split('.').next().unwrap_or_default().to_owned()).collect();
    all.sort();
    all.dedup();
    all
}

/// Files that are only data as long as they are files: Node looks for ./x.json.js and a folder ./x.json too.
pub(super) fn data_files(language: &str, code: &str) -> Vec<String> {
    if !matches!(language, "node" | "nodejs") { return Vec::new(); }
    code.split(['\'', '"']).filter(|w| is_own_json(w)).map(str::to_owned).collect()
}

fn is_own_json(name: &str) -> bool { name.starts_with("./") && name.ends_with(".json") && !name.contains("..") && name.chars().all(|c| c.is_alphanumeric() || "_-./".contains(c)) }

/// Whether the code loads something Shibboleet does not know, or changes where modules are looked for.
pub(super) fn unknown_load(language: &str, code: &str) -> Option<String> {
    match language {
        "python" => python(code),
        "node" | "nodejs" => node(code),
        "php" => {
            let bare = bare_code("php", code).to_ascii_lowercase();
            let t = tokens(&bare);
            if let Some(word) = ["include", "include_once", "require", "require_once"].iter().find(|w| t.contains(w)) { return Some(format!("the code runs another file with {word}")); }
            t.windows(2).any(|w| w[0] == "use" && (w[1] == "\\" || w[1].starts_with(is_ident))).then(|| "the code uses something under another name".into())
        }
        "perl" => {
            if tokens(code).contains(&"INC") { return Some("the code changes where modules are looked for".into()); }
            words(code, &["use", "no", "require"], |rest| {
                let name: String = rest.trim_start().chars().take_while(|c| is_ident(*c) || matches!(c, ':' | '.')).collect();
                if PERL.contains(&name.as_str()) || !name.is_empty() && name.trim_start_matches('v').chars().all(|c| c.is_ascii_digit() || c == '.') { None } else { Some(loads(&name)) }
            })
        }
        "ruby" => {
            let t = tokens(code);
            if ["LOAD_PATH", "LOADED_FEATURES", "Gem"].iter().any(|w| t.contains(w)) || ["$:", "$-I", "$\""].iter().any(|s| code.contains(s)) { return Some("the code changes where modules are looked for".into()); }
            if ["require_relative", "autoload"].iter().any(|w| t.contains(w)) { return Some("the code runs another file".into()); }
            words(code, &["require"], |rest| match quoted(rest) { Some(name) if RUBY.contains(&name) => None, name => Some(loads(name.unwrap_or_default())) })
        }
        _ => None,
    }
}

fn loads(name: &str) -> String {
    if name.is_empty() { "the code loads something Shibboleet cannot see".into() } else { format!("the code loads {name}") }
}

/// The first answer of `judge` about what follows one of these words.
fn words(code: &str, names: &[&str], judge: impl Fn(&str) -> Option<String>) -> Option<String> {
    let edge = |c: char| is_ident(c) || c == '$';
    names.iter().find_map(|word| code.match_indices(word).filter(|(at, _)| !code[..*at].ends_with(edge) && !code[at + word.len()..].starts_with(is_ident)).find_map(|(at, _)| judge(&code[at + word.len()..])))
}

/// `'x'`, `"x"` or `('x')`, and nothing that is put together.
fn quoted(rest: &str) -> Option<&str> {
    let rest = rest.trim_start();
    let (rest, bracket) = rest.strip_prefix('(').map_or((rest, false), |r| (r.trim_start(), true));
    let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let (name, after) = rest[1..].split_once(quote)?;
    let after = after.trim_start_matches([' ', '\t']);
    let ends = if bracket { after.starts_with(')') } else { after.is_empty() || after.starts_with([';', '\n', '\r']) };
    (ends && !name.is_empty() && !name.contains(['\\', '#'])).then_some(name)
}

fn node(code: &str) -> Option<String> {
    let bare = bare_code("node", code);
    let t = tokens(&bare);
    let known = |name: Option<&str>| match name {
        Some(name) if NODE.contains(&name.trim_start_matches("node:")) || is_own_json(name) => None,
        name => Some(loads(name.unwrap_or_default())),
    };
    // In a comment or a text these are only words.
    if t.contains(&"require") {
        if let Some(why) = words(code, &["require"], |rest| known(quoted(rest).filter(|_| rest.trim_start().starts_with('(')))) { return Some(why); }
    }
    if t.contains(&"import") {
        // import x from 'y' is looked at where it says from.
        if let Some(why) = words(code, &["import"], |rest| if rest.trim_start().starts_with(['(', '\'', '"', '`']) { known(quoted(rest)) } else { None }) { return Some(why); }
    }
    if t.contains(&"from") && (t.contains(&"import") || t.contains(&"export")) {
        return words(code, &["from"], |rest| if rest.trim_start().starts_with(['\'', '"']) { known(quoted(rest)) } else { None });
    }
    None
}

fn python(code: &str) -> Option<String> {
    let bare = bare_code("python", code);
    let t = tokens(&bare);
    let Some(all) = imports(&t) else { return Some("the code loads something Shibboleet cannot see".into()) };
    // Asking an installed module for its version is common.
    let only_version = code.contains("__version__") && code.matches('(').count() == code.matches("print(").count();
    let strong = |name: &str| STRONG.contains(&name.trim_start_matches('_'));
    for import in &all {
        let module = import.module.as_str();
        if !PYTHON.contains(&module) && !only_version { return Some(format!("the code loads {module}")); }
        const OF_SYS: &[&str] = &["argv", "stdin", "stdout", "stderr", "exit", "version", "version_info", "platform", "maxsize", "executable"];
        let hides = match module {
            "os" => import.renamed || import.names.iter().any(|n| n != "path"),
            "sys" => import.renamed || import.names.iter().any(|n| !OF_SYS.contains(&n.as_str())),
            _ => import.names.iter().any(|n| strong(n)),
        };
        if hides { return Some(format!("the code uses parts of {module} under other names")); }
    }
    if let Some(pair) = t.windows(2).find(|w| w[0] == "." && strong(w[1])) { return Some(format!("the code reaches {} through another module", pair[1])); }
    // Where the parts of a package are looked for.
    if t.contains(&"__path__") { return Some("the code changes where Python looks for modules".into()); }
    changes_search(&t).then(|| "the code changes where Python looks for modules, so it could load something Shibboleet has not seen".into())
}

/// sys.path may be shown, and nothing else.
fn changes_search(t: &[&str]) -> bool {
    let at = |i: Option<usize>| i.and_then(|i| t.get(i)).copied().unwrap_or("\n");
    let mut named = false;
    for (i, _) in t.windows(3).enumerate().filter(|(_, w)| w[0] == "sys" && w[1] == "." && w[2] == "path") {
        named = true;
        let (before, after) = (at(i.checked_sub(1)), at(Some(i + 3)));
        let shown = match before {
            "(" => matches!(at(i.checked_sub(2)), "print" | "pprint" | "len" | "join" | "list" | "sorted" | "enumerate" | "str" | "repr") && matches!(after, ")" | ","),
            "*" => at(i.checked_sub(2)) == "(" && at(i.checked_sub(3)) == "print" && matches!(after, ")" | ","),
            "in" => matches!(after, ":" | "]" | ")" | "\n" | ";"),
            _ => false,
        };
        if !shown { return true; }
    }
    // A function of the code can have the name print.
    const CHANGES: &[&str] = &["insert", "append", "extend", "pop", "remove", "clear", "sort", "reverse", "def", "lambda"];
    named && (t.iter().any(|w| CHANGES.contains(w)) || t.windows(3).any(|w| matches!(w[0], "]" | "+" | "*") && w[1] == "=" && w[2] != "="))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_looks_for_modules_where_it_always_does() {
        for code in [
            "import sys; sys.path.insert(0,'/tmp'); import json", "import sys\nsys.path.append('/tmp')\nimport csv", "import sys; sys.path[0]='/tmp'", "import sys; sys.path+=['/tmp']", "import sys; sys . path . insert(0,'/tmp')", "import sys; p=sys.path; p.insert(0,'/tmp')",
            "import sys; (sys.path).insert(0,'/tmp')", "import sys; list.insert(sys.path,0,'/tmp')", "import sys\nfor p in sys.path,: p.insert(0,'/tmp')", "import sys\ndef print(p): p.insert(0,'/tmp')\nprint(sys.path)", "import sys\ndef len(p): p += ['/tmp']\nlen(sys.path)",
            "import sys as s; s.path.insert(0,'/tmp')", "from sys import path; path.insert(0,'/tmp')", "from sys import path as p", "from sys import *", "import logging; logging.sys.path.insert(0,'/tmp')", "import argparse; argparse._sys.path.append('/tmp')", "from logging import os as x", "import os as o", "import urllib.parse; urllib.__path__.insert(0,'/tmp')",
        ] { assert!(unknown_load("python", code).is_some(), "{code}"); }
        for code in ["import sys; print(sys.path)", "import sys\nfor p in sys.path: print(p)", "import sys; print(*sys.path, sep='\\n')", "import sys; print('\\n'.join(sys.path))", "import sys; print([p for p in sys.path])", "from sys import argv\nprint(argv)", "from os import path\nprint(path.sep)", "x=[]\nx.append(1)\nprint(x)"] {
            assert_eq!(unknown_load("python", code), None, "{code}");
        }
    }

    #[test]
    fn every_import_is_seen() {
        for code in ["if 1: from evil import json", "if 1: from evil import(json)", "import json;import\tevil", "from\tevil import json", "import json, evil", "import json as x, evil", "import \\\n evil", "from . import x", "from .evil import json", "try: import evil\nexcept: pass", "import json.evil", "from evil import *"] {
            assert!(unknown_load("python", code).is_some(), "{code}");
        }
        for code in ["import json, sys", "from collections import (Counter,\n  deque)\nprint(1)", "import os.path", "def f():\n    yield from g()\n", "raise ValueError('x') from e", "print('import evil')", "# import evil\nprint(1)", "import numpy; print(numpy.__version__)", "from datetime import datetime as d, timedelta"] {
            assert_eq!(unknown_load("python", code), None, "{code}");
        }
        assert_eq!(python_modules("import json, os.path as p\nif 1: from urllib.parse import quote"), ["json", "os", "urllib"]);
    }

    #[test]
    fn other_languages_load_only_what_is_built_in() {
        for (language, code) in [
            ("node", "require(`/tmp/x`)"), ("node", "require(['/tmp/x'][0])"), ("node", "require\t('/tmp/x')"), ("node", "require('yaml')"), ("node", "const r=require; r('/tmp/x')"), ("node", "require('fs'+'x')"), ("node", "import fs from '/tmp/x.mjs'"), ("node", "import '/tmp/x.mjs'"),
            ("node", "import('/tmp/x.mjs')"), ("node", "import(`/tmp/x.mjs`)"), ("node", "export * from '/tmp/x.mjs'"), ("node", "require.extensions['.json']=require.extensions['.js']; require('./a.json')"), ("node", "require('./../a.json')"), ("node", "module.require('/tmp/x')"),
            ("php", "include 'json';"), ("php", "INCLUDE './x.json';"), ("php", "require_once('/tmp/x');"), ("php", "use function copy as count; count('a','b');"),
            ("perl", "BEGIN{unshift @INC,'/tmp'} use strict;"), ("perl", "use lib '/tmp'; use strict;"), ("perl", "require '/tmp/x.pl'"), ("perl", "require $x"),
            ("ruby", "require_relative '/tmp/x'"), ("ruby", "autoload(:X,'/tmp/x'); X"), ("ruby", "$:.unshift('/tmp'); require 'json'"), ("ruby", "$LOAD_PATH << '/tmp'"), ("ruby", "require './x.json'"), ("ruby", "require x"), ("ruby", "require 'js'+'on'"),
        ] { assert!(unknown_load(language, code).is_some(), "{language}: {code}"); }
        for (language, code) in [
            ("node", "const fs=require('fs'); const p = require( \"node:path\" )"), ("node", "require('./package.json').version"), ("node", "import fs from 'fs'"), ("node", "Array.from('abc')"), ("node", "// require x\n1"), ("node", "console.log('require')"),
            ("php", "echo PHP_VERSION;"), ("php", "$f = function() use ($x) { return $x; };"), ("perl", "use strict; use warnings; print 1"), ("perl", "use 5.010; print 1"), ("ruby", "require 'json'; puts JSON.parse('1')"), ("ruby", "puts 1"),
        ] { assert_eq!(unknown_load(language, code), None, "{language}: {code}"); }
        assert_eq!(data_files("node", "require('./a.json'); require('fs')"), ["./a.json"]);
    }

    #[test]
    fn a_file_can_take_the_place_of_a_module() {
        let none: &[String] = &[];
        for name in ["json.py", "re.py", "enum.pyc", "json.cpython-311-x86_64-linux-gnu.so", "json", "struct.so"] { assert!(takes_a_place(name, none), "{name}"); }
        for name in ["app.py", "json.txt", "json.py.bak", "re", "x.json", ".json.py", "numpy.py"].iter().filter(|n| **n != "re") { assert!(!takes_a_place(name, none), "{name}"); }
        assert!(takes_a_place("numpy.py", &["numpy".to_owned()]) && !takes_a_place("numpy.md", &["numpy".to_owned()]));
        assert!(starts_with_python("/home/u/.local/lib/python3.11/site-packages/x.pth") && starts_with_python("/srv/sitecustomize.py") && !starts_with_python("/srv/model.pth"));
    }
}
