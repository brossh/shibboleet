//! Code that a command writes into a file: `cat > test.js <<'EOF'`.
//!
//! Who starts such a file by its name gets it read first, see [`super::ordinary`]. But
//! `npm test`, `make` and `pytest` find their code themselves, and nobody reads it. To ask
//! about every file that is written would make work impossible. So Shibboleet reads the text while
//! it goes into the file, remembers for the session what in it needs a decision, and asks when
//! a tool that could run it starts.

use super::command_risk::{basename, classify_for_agent, normalized, under, Risk};
use super::hidden_code::reads_otherwise;
use super::ordinary::{runner_of, script_mark};
use super::programs::interpreter;

/// So many files of one session are remembered.
const MOST: usize = 200;

/// A file with code that the person has to know about before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Code {
    pub path: String,
    pub why: String,
    language: &'static str,
    /// Exactly this content can be allowed.
    pub mark: String,
}

/// Remember what goes into a file, or forget what was there before.
pub(super) fn note(all: &mut Vec<Code>, path: &str, text: &str, adds: bool) {
    let path = normalized(path);
    let before = all.iter().position(|code| code.path == path).map(|at| all.remove(at));
    let new = language_of(&path, text).and_then(|language| {
        risk(language, text).map(|why| Code { path: path.clone(), why, language, mark: script_mark(format!("{path}\n{text}").as_bytes()) })
    });
    all.extend(new.or(before.filter(|_| adds)));
    if all.len() > MOST { all.remove(0); }
}

/// The first of these files that `tool` could run when it works in one of `folders`.
/// `None` in place of the folders: nobody knows where it works.
pub(super) fn met<'a>(all: &'a [Code], tool: &str, folders: Option<&[String]>, allowed: &[String]) -> Option<&'a Code> {
    let near = |code: &Code| folders.is_none_or(|folders| folders.iter().any(|folder| {
        let home = code.path.rsplit_once('/').map_or("", |(home, _)| home);
        // make -C sub, and a package.json further up
        code.path == *folder || under(&code.path, &[folder.as_str()]) || home == folder || under(folder, &[home])
    }));
    all.iter().find(|code| runs(tool, code.language) && near(code) && !allowed.contains(&code.mark))
}

/// Whether this tool of a project can start code in this language.
fn runs(tool: &str, language: &str) -> bool {
    match tool {
        "black" | "ruff" | "isort" | "flake8" | "gofmt" | "rustfmt" | "shellcheck" | "yamllint" | "hadolint" | "ansible-lint"
        | "gcc" | "g++" | "cc" | "c++" | "clang" | "clang++" | "clippy-driver" | "rustc" | "ld" | "ar" | "javac" | "java" => false,
        "pytest" | "tox" | "mypy" | "pylint" | "python3 -m unittest" => language == "python",
        "jest" | "vitest" | "vite" | "webpack" | "eslint" | "tsc" | "prettier" => language == "node",
        "npm" | "pnpm" | "yarn" => matches!(language, "node" | "shell" | "package"),
        "phpunit" | "composer" => matches!(language, "php" | "shell"),
        "rspec" | "rubocop" | "rails" | "rake" | "bundle" => matches!(language, "ruby" | "shell"),
        "go" => language == "go",
        "cargo" => language == "rust",
        // These start whatever their files say.
        _ => true,
    }
}

fn language_of(path: &str, text: &str) -> Option<&'static str> {
    let name = basename(path);
    Some(match name {
        "Makefile" | "makefile" | "GNUmakefile" => "make",
        "package.json" => "package",
        "Rakefile" | "Gemfile" => "ruby",
        _ => match name.rsplit_once('.').map(|(_, end)| end) {
            Some("mk") => "make",
            Some("py") => "python",
            Some("js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx") => "node",
            Some("pl" | "pm") => "perl",
            Some("rb" | "rake") => "ruby",
            Some("php") => "php",
            Some("sh" | "bash") => "shell",
            Some("go") => "go",
            Some("rs") => "rust",
            _ if text.starts_with("#!") => match interpreter(&runner_of(text, "")) {
                Some("python") => "python",
                Some("node") => "node",
                Some("perl") => "perl",
                Some("ruby") => "ruby",
                Some("php") => "php",
                _ => "shell",
            },
            _ => return None,
        },
    })
}

/// What in this code needs a decision. Programs of a project write files, ask the network and
/// have calls Shibboleet does not know; that is their work. Here it is only about code that starts
/// other programs, deletes, hides what it is, or touches keys and what runs at login.
fn risk(language: &str, text: &str) -> Option<String> {
    match language {
        "shell" => return shell(text),
        "make" => return recipes(text),
        "package" => {
            let package: serde_json::Value = serde_json::from_str(text).ok()?;
            return package.get("scripts")?.as_object()?.values().filter_map(|line| line.as_str()).find_map(shell);
        }
        _ => {}
    }
    if let Some(why) = reads_otherwise(language, text) { return Some(why); }
    const TOUCHES: &[&str] = &["/.ssh", "authorized_keys", "id_rsa", "id_ed25519", "/etc/shadow", "/etc/sudoers", "/etc/passwd", "/etc/cron", "/etc/ld.so", ".bashrc", ".bash_profile", ".zshrc", ".aws/credentials"];
    let comment = if matches!(language, "node" | "go" | "rust") { "//" } else { "#" };
    let code: String = text.lines().filter(|line| !line.trim_start().starts_with(comment)).flat_map(|line| [line, "\n"]).collect();
    if let Some(name) = TOUCHES.iter().find(|name| code.contains(**name)) { return Some(format!("the code names {name}")); }
    let (words, parts, calls): (&[&str], &[&str], &[&str]) = match language {
        "python" => (
            &["subprocess", "ctypes", "rmtree", "__import__", "import_module", "__builtins__", "popen", "unlink", "rmdir", "removedirs", "execv", "execve", "execvp", "execvpe", "execl", "execle", "execlp", "spawnl", "spawnv", "spawnvp", "posix_spawn", "create_subprocess_exec", "create_subprocess_shell"],
            &["os.remove", "getattr(os", "getattr(builtins"], &["eval", "exec"]),
        "node" => (
            &["child_process", "execSync", "spawnSync", "execFile", "execFileSync", "unlink", "unlinkSync", "rmSync", "rmdir", "rmdirSync", "mainModule"],
            &["fs.rm(", "promises.rm(", "process.binding", "process.kill", "new Function", "Bun.spawn", "Deno.Command"], &["eval"]),
        "perl" => (&["qx", "unlink", "rmtree", "remove_tree", "rmdir"], &[], &["system", "exec", "eval"]),
        "ruby" => (&["Open3", "popen"], &["%x", "FileUtils.rm", "File.delete", "File.unlink", "Dir.rmdir", "Dir.delete", "PTY."], &["system", "exec", "spawn", "eval"]),
        "php" => (&["shell_exec", "passthru", "proc_open", "popen", "pcntl_exec", "unlink", "rmdir"], &[], &["exec", "system", "eval"]),
        "go" => (&["syscall", "RemoveAll"], &["\"os/exec\"", "os.Remove("], &[]),
        "rust" => (&["remove_dir_all", "remove_file", "remove_dir"], &["process::Command", "Command::new"], &[]),
        _ => return None,
    };
    let found = words.iter().find(|word| alone(&code, word).next().is_some())
        .or_else(|| parts.iter().find(|part| code.contains(**part)))
        .or_else(|| calls.iter().find(|name| called(language, &code, name)));
    if let Some(name) = found { return Some(format!("the code uses {}", name.trim_matches(['(', '"', '.']))); }
    // import os as o; o.system(…), but platform.system() only says what the server is.
    if language == "python" && (alone(&code, "system").any(|at| code[..at].ends_with('.') && !code[..at].ends_with("platform.") && code[at..].starts_with("system(")) || code.lines().any(|line| {
        line.trim_start().strip_prefix("from os import").is_some_and(|names| ["system", "remove"].iter().any(|name| alone(names, name).next().is_some()))
    })) { return Some("the code uses system or remove of os".into()); }
    if language == "node" && put_together(&code) { return Some("the code loads something whose name is only put together when it runs".into()); }
    if matches!(language, "perl" | "ruby" | "php") && has_backticks(&code, language) { return Some("the code starts a program with ` `".into()); }
    None
}

/// Where this word stands on its own.
fn alone<'a>(code: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(word).map(|(at, _)| at).filter(move |at| !code[..*at].ends_with(part) && !code[at + word.len()..].starts_with(part))
}

/// A call of the function itself, and not of something else that has such a method: regex.exec(x)
fn called(language: &str, code: &str, name: &str) -> bool {
    alone(code, name).any(|at| {
        let (before, rest) = (code[..at].trim_end_matches([' ', '\t']), &code[at + name.len()..]);
        if before.ends_with(['.', '$', ':', '>', '@', '%']) || ["def", "function", "sub", "fn"].iter().any(|word| before.ends_with(word)) { return false; }
        let next = rest.trim_start_matches([' ', '\t']);
        next.starts_with('(') || matches!(language, "perl" | "ruby") && next.len() < rest.len() && next.starts_with(['"', '\'', '$', '`', '@'])
    })
}

/// require('child_' + 'process')
fn put_together(code: &str) -> bool {
    alone(code, "require").any(|at| {
        let Some(name) = code[at + "require".len()..].trim_start().strip_prefix('(').map(str::trim_start) else { return false };
        let Some(quote) = name.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) else { return !name.starts_with(')') };
        let Some((inside, rest)) = name[1..].split_once(quote) else { return true };
        inside.contains(['\\', '$']) || !rest.trim_start().starts_with([')', ','])
    })
}

/// In quotes they mean nothing, and SQL is full of them.
fn has_backticks(code: &str, language: &str) -> bool {
    let mut quote = None;
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\\') => { chars.next(); }
            (Some(open), c) => if c == open { quote = None; },
            (None, '\'' | '"') => quote = Some(c),
            (None, '/') if language == "php" && chars.peek() == Some(&'/') => while chars.next_if(|c| *c != '\n').is_some() {},
            (None, '#') => while chars.next_if(|c| *c != '\n').is_some() {},
            (None, '`') => return true,
            _ => {}
        }
    }
    false
}

/// What a shell would do with this text, without what every project does: rm -rf dist
fn shell(text: &str) -> Option<String> {
    let own = |path: &str| !path.starts_with(['/', '~', '-']) && !path.contains("..") && (path.starts_with(|c: char| c.is_alphanumeric() || c == '.' || c == '_') || path.starts_with("*."))
        && !matches!(path, "." | "./") && path != "./*" && path.chars().all(|c| c.is_alphanumeric() || "._-/*".contains(c));
    let tidies = |part: &str| {
        let mut words = part.split_whitespace();
        words.next() == Some("rm") && words.filter(|word| !word.starts_with('-')).all(own)
    };
    let mut rest = String::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split("&&").collect();
        let parts: Vec<String> = parts.iter().map(|part| part.split(';').map(|part| if tidies(part) { " true " } else { part }).collect::<Vec<_>>().join(";")).collect();
        rest.push_str(&parts.join("&&"));
        rest.push('\n');
    }
    match classify_for_agent(&rest) { Risk::Dangerous(why) => Some(why), Risk::Safe => None }
}

/// The lines of a Makefile that a shell gets.
fn recipes(text: &str) -> Option<String> {
    let text = text.replace("\\\n", " ");
    let mut values: Vec<(&str, &str)> = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('\t')) {
        if let Some((name, value)) = line.split_once('=') { values.push((name.trim_end_matches([':', '?', '+', ' ']).trim(), value.trim())); }
    }
    let filled = |line: &str| {
        let mut out = String::new();
        let mut rest = line;
        while let Some((before, after)) = rest.split_once('$') {
            out.push_str(before);
            let Some(sign) = after.chars().next() else { return out };
            let after_sign = &after[sign.len_utf8()..];
            let close = match sign { '(' => ')', '{' => '}', _ => {
                // $$x is a variable of the shell, and $@ a file of the project.
                out.push(if sign == '$' { '$' } else { 'x' });
                rest = after_sign;
                continue;
            } };
            let (name, after) = after_sign.split_once(close).unwrap_or((after_sign, ""));
            out.push_str(values.iter().rev().find(|(known, value)| *known == name && !value.contains('$')).map_or("x", |(_, value)| *value));
            rest = after;
        }
        out + rest
    };
    let asked = text.split("$(shell ").skip(1).filter_map(|rest| rest.split(')').next()).map(filled);
    let orders = text.lines().filter_map(|line| line.strip_prefix('\t').or_else(|| line.split_once(':').and_then(|(_, rest)| rest.split_once(';')).map(|(_, order)| order)));
    let orders = orders.map(|line| filled(line.trim_start().trim_start_matches(['@', '-', '+', ' '])));
    asked.chain(orders).find_map(|line| shell(&line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn why(path: &str, text: &str) -> Option<String> {
        let mut all = Vec::new();
        note(&mut all, path, text, false);
        all.pop().map(|code| code.why)
    }

    #[test]
    fn ordinary_code_of_a_project_is_not_remembered() {
        for (path, text) in [
            ("/p/app.js", "const express = require('express');\nconst m = /a(b)/.exec(line);\nconst t = `x ${m}`;\nfs.writeFileSync('out.json', JSON.stringify(m));\napp.listen(3000);\n"),
            ("/p/app.test.ts", "import { sum } from './sum';\n// eval( would be bad\ntest('adds', () => expect(sum(1, 2)).toBe(3));\nlist.remove(x);\n"),
            ("/p/tests/test_app.py", "import os, platform, pytest\nfrom app import create\n\ndef test_a(tmp_path):\n    (tmp_path / 'a').write_text('x')\n    items.remove(1)\n    model.eval()\n    assert platform.system() and create(os.environ['X'])\n"),
            ("/p/x.php", "<?php\n$rows = $db->query(\"SELECT `id` FROM `users`\");\n$stmt->exec();\necho json_encode($rows);\n"),
            ("/p/x.rb", "require 'json'\nRSpec.describe Shop do\n  it('works') { expect(shop.system).to eq 1 }\nend\n"),
            ("/p/x.pl", "use strict;\nmy $x = eval { risky() };\nprint \"done\\n\";\n"),
            ("/p/main.go", "package main\n\nimport (\n\t\"fmt\"\n\t\"net/http\"\n)\n\nfunc main() { fmt.Println(http.StatusOK) }\n"),
            ("/p/src/lib.rs", "pub fn sum(a: i32, b: i32) -> i32 { a + b }\n"),
            ("/p/build.sh", "#!/bin/bash\nset -e\nrm -rf dist && mkdir -p dist\nnpm ci\nnpm run build\n"),
            ("/p/Makefile", "BUILD = out\nCC ?= gcc\n\nall: app\n\napp: main.c\n\t$(CC) -o $@ $<\n\ntest:\n\t@pytest -q\n\nclean:\n\trm -rf $(BUILD) *.o\n"),
            ("/p/package.json", "{\"name\": \"a\", \"scripts\": {\"clean\": \"rm -rf dist\", \"build\": \"tsc && node x.js\", \"test\": \"jest\"}}"),
            ("/p/README.md", "Run `rm -rf /srv` never.\n"),
            ("/p/notes.txt", "subprocess\n"),
        ] { assert_eq!(why(path, text), None, "{path}"); }
    }

    #[test]
    fn code_that_starts_or_deletes_something_is_remembered() {
        for (path, text) in [
            ("/p/a.js", "require('child_process').execSync('ls')\n"), ("/p/a.js", "require('child_' + 'process')\n"), ("/p/a.js", "fs.rmSync('/srv/x', {recursive: true})\n"), ("/p/a.mjs", "eval(text)\n"),
            ("/p/a.py", "import subprocess\n"), ("/p/a.py", "import os as o\no.system('ls')\n"), ("/p/a.py", "from os import system\n"), ("/p/a.py", "print(open('/home/u/.ssh/config').read())\n"),
            ("/p/a.pl", "system 'ls';\n"), ("/p/a.pl", "my $x = `ls`;\n"), ("/p/a.rb", "system \"ls\"\n"), ("/p/a.rb", "FileUtils.rm_rf('/srv/x')\n"),
            ("/p/a.php", "<?php exec('ls');\n"), ("/p/a.php", "<?php echo `ls`;\n"), ("/p/a.go", "import \"os/exec\"\n"), ("/p/build.rs", "std::process::Command::new(\"ls\");\n"),
            ("/p/a.sh", "systemctl restart app\n"), ("/p/a.sh", "rm -rf /srv/x\n"), ("/p/run", "#!/bin/sh\nsystemctl stop app\n"),
            ("/p/Makefile", "DIR = /srv/x\nclean:\n\trm -rf $(DIR)\n"), ("/p/Makefile", "test: ; systemctl restart app\n"),
            ("/p/package.json", "{\"scripts\": {\"test\": \"systemctl restart app\"}}"),
        ] { assert!(why(path, text).is_some(), "{path}: {text}"); }
    }

    #[test]
    fn a_new_text_takes_the_place_of_the_old_one() {
        let mut all = Vec::new();
        note(&mut all, "/p/a.py", "import subprocess\n", false);
        note(&mut all, "/p/a.py", "print(1)\n", true);
        assert_eq!(all.len(), 1, "it was only added to it");
        let here = ["/p".to_owned()];
        let found = met(&all, "pytest", Some(&here), &[]).unwrap();
        assert!(met(&all, "pytest", Some(&here), std::slice::from_ref(&found.mark)).is_none());
        assert!(met(&all, "pytest", Some(&["/p/sub".to_owned()]), &[]).is_some() && met(&all, "pytest", Some(&["/q".to_owned()]), &[]).is_none());
        assert!(met(&all, "jest", Some(&here), &[]).is_none() && met(&all, "make", None, &[]).is_some());
        note(&mut all, "/p/a.py", "print(1)\n", false);
        assert!(all.is_empty());
    }
}
