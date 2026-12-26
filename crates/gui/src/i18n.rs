//! Translations of the interface.
//!
//! The English text in the code is the key, as in gettext:
//!
//! ```ignore
//! ui.button(tr("Save"));
//! ui.label(tr!("Copied to {folder}", folder));
//! ui.label(tr!("One file" | "{n} files" % count));
//! ```
//!
//! A language is one file, `translations/<code>.po`; the build finds it by itself.
//! `cargo test -p gui --lib i18n` checks the files, and with the variable
//! `BROSSH_UPDATE_TRANSLATIONS=1` it puts new texts from the code into them.
//! What is not translated yet stays English.
//!
//! What AI agents, logs and the control interface read is always English: `core` and the
//! other modules they are answered from do not translate anything. A window that shows a
//! sentence of the core calls [`shown`] for it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Once, OnceLock, RwLock};

use tr::{MoTranslator, Translator};

use crate::core_texts::TEXTS;

/// `(code, name in the language itself, compiled file)`, made by `build.rs`.
const FILES: &[(&str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/translations.rs"));

/// The language of the texts in the code.
pub const ENGLISH: &str = "en";

struct Language {
    code: &'static str,
    name: &'static str,
    compiled: &'static [u8],
    catalog: OnceLock<Option<MoTranslator>>,
}

impl Language {
    fn catalog(&'static self) -> Option<&'static MoTranslator> {
        self.catalog
            .get_or_init(|| {
                MoTranslator::from_vec_u8(self.compiled.to_vec())
                    .inspect_err(|error| log::error!("translation {}: {error}", self.code))
                    .ok()
            })
            .as_ref()
    }
}

fn languages() -> &'static [Language] {
    static ALL: OnceLock<Vec<Language>> = OnceLock::new();
    ALL.get_or_init(|| FILES.iter().map(|(code, name, compiled)| Language { code, name, compiled, catalog: OnceLock::new() }).collect())
}

/// The languages to choose from: the code and the name in the language itself,
/// which is `Language-Team` of the file.
pub fn choices() -> impl Iterator<Item = (&'static str, &'static str)> {
    std::iter::once((ENGLISH, "English")).chain(languages().iter().map(|language| (language.code, language.name)))
}

static CURRENT: RwLock<Option<&'static Language>> = RwLock::new(None);

#[cfg(test)]
thread_local! {
    // Tests run side by side, and most of them look for English texts.
    static OF_THIS_TEST: std::cell::Cell<Option<&'static Language>> = const { std::cell::Cell::new(None) };
}

fn current() -> Option<&'static MoTranslator> {
    #[cfg(test)]
    let language = OF_THIS_TEST.get();
    #[cfg(not(test))]
    let language = *CURRENT.read().unwrap_or_else(|e| e.into_inner());
    language?.catalog()
}

/// Show the interface in this language from now on; an unknown code is English.
pub fn set_language(code: &str) {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| tr::set_translator!(Chosen));
    let language = languages().iter().find(|language| language.code == code);
    #[cfg(test)]
    OF_THIS_TEST.set(language);
    if !cfg!(test) {
        *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = language;
    }
}

/// The text in the chosen language. For texts with parts to fill in there is `tr!`.
pub fn tr(text: &'static str) -> &'static str {
    match current().map(|catalog| catalog.translate(text, None)) {
        Some(Cow::Borrowed(translated)) if !translated.is_empty() => translated,
        _ => text,
    }
}

/// Names a text for the translators where it cannot be translated yet, as in a `const`;
/// `tr` is called where it is shown.
pub const fn mark(text: &'static str) -> &'static str {
    text
}

/// A sentence of the core, cut at the parts that are filled in.
struct Sentence {
    text: &'static str,
    /// What stands around the parts, one more than there are parts.
    fixed: Vec<&'static str>,
    names: Vec<&'static str>,
}

impl Sentence {
    fn new(text: &'static str) -> Self {
        let (mut fixed, mut names, mut rest) = (Vec::new(), Vec::new(), text);
        while let Some((before, (name, after))) = rest.split_once('{').and_then(|(before, part)| Some((before, part.split_once('}')?))) {
            fixed.push(before);
            names.push(name);
            rest = after;
        }
        fixed.push(rest);
        Self { text, fixed, names }
    }

    fn weight(&self) -> usize { self.fixed.iter().map(|part| part.len()).sum() }

    /// The parts of `said`, if it is this sentence.
    fn parts<'a>(&self, said: &'a str) -> Option<Vec<&'a str>> {
        let (first, others) = self.fixed.split_first()?;
        let (last, middle) = others.split_last()?;
        let mut rest = said.strip_prefix(first)?.strip_suffix(last)?;
        let mut parts = Vec::with_capacity(self.names.len());
        for fixed in middle {
            let (part, after) = rest.split_once(fixed)?;
            parts.push(part);
            rest = after;
        }
        parts.push(rest);
        Some(parts)
    }

    /// The translation with the parts in their places; a part can be a sentence itself.
    fn filled(&self, parts: &[&str], depth: usize) -> String {
        const SENTENCES: &[&str] = &["0", "e", "error", "how", "kind", "msg", "place", "problem", "r", "reason", "real", "source", "text", "what", "why"];
        let (mut out, mut rest, mut unnamed) = (String::new(), tr(self.text), 0);
        while let Some((before, (name, after))) = rest.split_once('{').and_then(|(before, part)| Some((before, part.split_once('}')?))) {
            out.push_str(before);
            let at = if name.is_empty() {
                unnamed += 1;
                self.names.iter().enumerate().filter(|(_, n)| n.is_empty()).nth(unnamed - 1).map(|(at, _)| at)
            } else {
                self.names.iter().position(|n| *n == name)
            };
            let part = at.and_then(|at| parts.get(at)).copied().unwrap_or_default();
            let sentence = if name.is_empty() { part.contains(' ') } else { SENTENCES.contains(&name) };
            out.push_str(&if sentence { translated(part, depth + 1) } else { None }.unwrap_or_else(|| part.to_owned()));
            rest = after;
        }
        out + rest
    }
}

fn sentences() -> &'static (HashMap<&'static str, &'static str>, Vec<Sentence>) {
    static ALL: OnceLock<(HashMap<&'static str, &'static str>, Vec<Sentence>)> = OnceLock::new();
    ALL.get_or_init(|| {
        let (open, whole): (Vec<&'static str>, Vec<&'static str>) = TEXTS.iter().partition(|text| text.contains('{'));
        let mut open: Vec<Sentence> = open.into_iter().map(Sentence::new).collect();
        // The one that says most about a text comes first.
        open.sort_by_key(|sentence| std::cmp::Reverse(sentence.weight()));
        (whole.into_iter().map(|text| (text, text)).collect(), open)
    })
}

fn translated(text: &str, depth: usize) -> Option<String> {
    if depth > 4 || text.is_empty() { return None; }
    let (whole, open) = sentences();
    if let Some(text) = whole.get(text) { return Some(tr(text).to_owned()); }
    let several = |text: &str| ["\n", ". ", "; "].iter().any(|end| text.contains(end));
    let found = open.iter().find_map(|sentence| Some((sentence, sentence.parts(text)?)));
    if let Some((sentence, parts)) = found.as_ref().filter(|(_, parts)| !parts.iter().any(|part| several(part))) {
        return Some(sentence.filled(parts, depth));
    }
    for end in ["\n", ". ", "; "] {
        if !text.contains(end) { continue; }
        let pieces: Vec<(&str, Option<String>)> = text.split(end).map(|piece| (piece, translated(piece, depth + 1))).collect();
        if pieces.iter().any(|(_, translated)| translated.is_some()) {
            return Some(pieces.into_iter().map(|(piece, translated)| translated.unwrap_or_else(|| piece.to_owned())).collect::<Vec<_>>().join(end));
        }
    }
    if let Some((sentence, parts)) = found { return Some(sentence.filled(&parts, depth)); }
    if let Some(text) = text.strip_suffix('.') { return translated(text, depth + 1).map(|text| text + "."); }
    // `Could not …: no such file`: what stands before is a text of the window already.
    if let Some((before, after)) = text.split_once(": ") {
        if let Some(after) = translated(after, depth) { return Some(format!("{before}: {after}")); }
    }
    let first = text.chars().next().filter(|c| c.is_ascii_uppercase())?;
    let small = translated(&format!("{}{}", first.to_ascii_lowercase(), &text[1..]), depth + 4)?;
    let mut letters = small.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect())
}

/// A sentence of the core for a person to read, in the chosen language. It is
/// translated only here, so that agents and logs get the English one.
pub fn shown(text: impl AsRef<str>) -> String {
    thread_local!(static KNOWN: RefCell<HashMap<String, String>> = RefCell::default());
    let text = text.as_ref();
    let Some(catalog) = current() else { return text.to_owned() };
    // One catalog per language, and it stays where it is.
    let key = format!("{:p} {text}", catalog);
    if let Some(known) = KNOWN.with_borrow(|known| known.get(&key).cloned()) { return known; }
    let result = translated(text, 0).unwrap_or_else(|| text.to_owned());
    KNOWN.with_borrow_mut(|known| {
        if known.len() > 1000 { known.clear(); }
        known.insert(key, result.clone());
    });
    result
}

/// What `tr!` asks. A text without a translation is empty in the file.
struct Chosen;

impl Translator for Chosen {
    fn translate<'a>(&'a self, text: &'a str, context: Option<&'a str>) -> Cow<'a, str> {
        // The reader of the `tr` library takes the context for the text and the text for the context.
        let (key, second) = context.map_or((text, None), |context| (context, Some(text)));
        current().map(|catalog| catalog.translate(key, second)).filter(|t| !t.is_empty() && (context.is_none() || t != key)).unwrap_or(Cow::Borrowed(text))
    }

    fn ntranslate<'a>(&'a self, n: u64, one: &'a str, many: &'a str, context: Option<&'a str>) -> Cow<'a, str> {
        debug_assert!(context.is_none(), "a plural with a context is not read correctly, see `translate`");
        current().map(|catalog| catalog.ntranslate(n, one, many, context)).filter(|t| !t.is_empty())
            .unwrap_or(Cow::Borrowed(if n == 1 { one } else { many }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_has_its_three_forms_and_the_rest_stays_english() {
        let after = |n: usize| tr!("{n} minute after unlocking" | "{n} minutes after unlocking" % n);
        assert_eq!((tr("Save"), after(1), after(5)), ("Save", "1 minute after unlocking".into(), "5 minutes after unlocking".into()));
        set_language("ru");
        assert!(current().is_some(), "the Russian file is not read");
        assert_eq!(tr("Save"), "Сохранить");
        for (n, word) in [(1, "минуту"), (2, "минуты"), (5, "минут"), (11, "минут"), (21, "минуту"), (104, "минуты")] {
            assert_eq!(after(n), format!("Через {n} {word} после разблокировки"));
        }
        assert_eq!(tr("not in any file"), "not in any file");
        assert_eq!((tr!("port" => "Forward"), tr("Forward")), ("Пробросить".into(), "Вперёд"));
        assert_eq!(tr!("no such context" => "Forward"), "Forward");
        let what = "x";
        assert_eq!(tr!("not in any file: {what}", what), "not in any file: x");
        set_language("no such language");
        assert_eq!(tr("Save"), "Save");
        assert!(choices().any(|choice| choice == ("ru", "Русский")));
    }

    #[test]
    fn sentences_of_the_core_are_translated_where_they_are_shown() {
        let said = "web: could not mount the remote folder: /mnt/web: the folder is not empty";
        assert_eq!(shown(said), said);
        set_language("ru");
        assert_eq!(shown(said), "web: не удалось подключить папку сервера: /mnt/web: папка не пустая");
        assert_eq!(shown("changes firewall rules; deletes /etc/a b"), "меняет правила межсетевого экрана; удаляет /etc/a b");
        assert_eq!(shown("Permission denied"), "Нет прав");
        assert_eq!(shown("Не удалось: no such file or directory"), "Не удалось: такого файла или папки нет");
        // What nobody has translated, and names that look like words, stay as they are.
        assert_eq!(shown("deletes the network"), "удаляет the network");
        assert_eq!(shown("some words of a server"), "some words of a server");
        for text in TEXTS { assert_eq!(shown(text), tr(text), "another sentence takes its place"); }
    }

    /// The sources without their tests: the path from `crates` and the code.
    fn sources() -> Vec<(String, String)> {
        fn read(folder: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
            for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()) {
                if path.is_dir() { read(&path, into) } else if path.extension().is_some_and(|e| e == "rs") { into.push(path) }
            }
        }
        let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut paths = Vec::new();
        for folder in std::fs::read_dir(crates).expect("crates").flatten() { read(&folder.path().join("src"), &mut paths); }
        paths.into_iter().map(|path| {
            let code = std::fs::read_to_string(&path).expect("source").replace("\r\n", "\n");
            (path.strip_prefix(crates).unwrap().to_string_lossy().replace('\\', "/"), code)
        }).collect()
    }

    #[test]
    fn every_sentence_of_the_core_still_stands_in_the_code() {
        let mut code = String::new();
        for (path, source) in sources() {
            if path.ends_with("core_texts.rs") { continue; }
            let mut lines = source.split("\\\n");
            code.push_str(lines.next().unwrap_or_default());
            for line in lines { code.push_str(line.trim_start()); }
        }
        let gone: Vec<_> = TEXTS.iter().filter(|text| {
            let text = text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
            !code.contains(&format!("\"{text}\""))
        }).collect();
        assert!(gone.is_empty(), "take these out of core_texts.rs or write them as the code does now: {gone:#?}");
    }

    /// Agents get English only: nothing they are answered from may translate.
    #[test]
    fn what_agents_read_is_never_translated() {
        const THEIRS: &[&str] = &["gui/src/core/", "gui/src/mcp.rs", "gui/src/terminal_agent.rs", "gui/src/transfers", "gui/src/mirror.rs", "gui/src/remote_fs",
            "gui/src/remote_edit.rs", "gui/src/line_endings.rs", "gui/src/pty_command.rs", "gui/src/shell_cwd.rs"];
        let mut seen = 0;
        for (path, code) in sources() {
            if path.starts_with("gui/") && !THEIRS.iter().any(|theirs| path.starts_with(theirs)) { continue; }
            seen += 1;
            for call in ["i18n", "tr(", "tr!("] {
                let used = code.match_indices(call).any(|(at, _)| !code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.'));
                assert!(!used, "{path} uses `{call}`: agents would read the language of the window");
            }
        }
        assert!(seen > 60, "only {seen} files were looked at");
    }

    /// One text of the code: the context, the text and its plural.
    type Text = (String, String, String);

    /// The string literal at the start of `code`, and what follows it.
    fn literal(code: &str) -> Option<(String, &str)> {
        let code = code.trim_start();
        if let Some(raw) = code.strip_prefix('r') {
            let marks = raw.len() - raw.trim_start_matches('#').len();
            let end = format!("\"{}", "#".repeat(marks));
            let (text, rest) = raw[marks..].strip_prefix('"')?.split_once(&end)?;
            return Some((text.into(), rest));
        }
        let mut rest = code.strip_prefix('"')?;
        let mut text = String::new();
        loop {
            let next = rest.chars().next()?;
            rest = &rest[next.len_utf8()..];
            match next {
                '"' => return Some((text, rest)),
                '\\' => {
                    let escaped = rest.chars().next()?;
                    rest = &rest[escaped.len_utf8()..];
                    match escaped {
                        'n' => text.push('\n'),
                        't' => text.push('\t'),
                        'u' => {
                            let (hex, after) = rest.strip_prefix('{')?.split_once('}')?;
                            text.push(char::from_u32(u32::from_str_radix(hex, 16).ok()?)?);
                            rest = after;
                        }
                        '\r' | '\n' => rest = rest.trim_start(),
                        other => text.push(other),
                    }
                }
                other => text.push(other),
            }
        }
    }

    /// Every text given to `tr`, `tr!` and `mark`, with the file it is in.
    fn texts() -> Vec<(Text, String)> {
        fn files(folder: &std::path::Path, into: &mut Vec<std::path::PathBuf>) {
            for path in std::fs::read_dir(folder).expect("sources").flatten().map(|entry| entry.path()) {
                if path.is_dir() { files(&path, into) } else if path.extension().is_some_and(|e| e == "rs") { into.push(path) }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let (mut paths, mut found) = (Vec::new(), Vec::<(Text, String)>::new());
        files(&src, &mut paths);
        paths.sort();
        for path in paths.iter().filter(|path| !path.ends_with("i18n.rs")) {
            let code = std::fs::read_to_string(path).expect("source");
            let file = path.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            for call in ["tr(", "tr!(", "mark("] {
                for (at, _) in code.match_indices(call) {
                    if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.') { continue; }
                    let Some((mut text, mut rest)) = literal(&code[at + call.len()..]) else { continue };
                    let (mut context, mut plural) = (String::new(), String::new());
                    if let Some((next, after)) = rest.trim_start().strip_prefix("=>").and_then(literal) {
                        (context, text, rest) = (text, next, after);
                    }
                    if let Some((next, _)) = rest.trim_start().strip_prefix('|').and_then(literal) { plural = next; }
                    let text = (context, text, plural);
                    // Test data of the terminal marks its prompts with escape codes.
                    if text.1.contains("x1b") { continue; }
                    if !found.iter().any(|(known, _)| *known == text) { found.push((text, file.clone())); }
                }
            }
        }
        found
    }

    /// `{}` and `{name}` of a text, in the order of the alphabet.
    fn parts(text: &str) -> Vec<&str> {
        let mut parts: Vec<_> = text.split('{').skip(1).filter_map(|part| part.split_once('}')).map(|(name, _)| name).collect();
        parts.sort_unstable();
        parts
    }

    #[test]
    fn translations_fit_the_texts_of_the_code() {
        use polib::message::{Message, MessageMutView, MessageView};
        let texts = texts();
        assert!(texts.len() > 1000, "only {} texts were found in the code", texts.len());
        for language in languages() {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("translations/{}.po", language.code));
            let mut old = polib::po_file::parse(&path).expect(language.code);
            let mut wrong = Vec::new();
            for message in old.messages() {
                let (text, forms) = if message.is_plural() {
                    (message.msgid_plural().unwrap(), message.msgstr_plural().unwrap().clone())
                } else {
                    (message.msgid(), vec![message.msgstr().unwrap().to_owned()])
                };
                if forms.iter().all(String::is_empty) { continue; }
                if message.is_plural() && forms.len() != old.metadata.plural_rules.nplurals { wrong.push(format!("{text}: not all plural forms")); }
                for form in forms {
                    if form.is_empty() || parts(&form) != parts(text) { wrong.push(format!("{text}\n    {form}")); }
                }
            }
            assert!(wrong.is_empty(), "{}: the parts in braces differ:\n{}", language.code, wrong.join("\n"));

            let some = |s: &String| (!s.is_empty()).then(|| s.clone());
            let done = texts.iter().filter(|((context, text, plural), _)| {
                old.find_message(some(context).as_deref(), text, some(plural).as_deref()).is_some_and(|message| message.is_translated())
            }).count();
            println!("{}: {done} of {} texts are translated", language.code, texts.len());
            if std::env::var_os("BROSSH_UPDATE_TRANSLATIONS").is_none() { continue; }

            let mut new = polib::catalog::Catalog::new(old.metadata.clone());
            for (text, file) in &texts {
                let mut message = old.detach_message(some(&text.0).as_deref(), &text.1, some(&text.2).as_deref()).unwrap_or_else(|| {
                    let mut message = if text.2.is_empty() { Message::build_singular() } else { Message::build_plural() };
                    if !text.0.is_empty() { message.with_msgctxt(text.0.clone()); }
                    message.with_msgid(text.1.clone());
                    if !text.2.is_empty() {
                        message.with_msgid_plural(text.2.clone()).with_msgstr_plural(vec![String::new(); old.metadata.plural_rules.nplurals]);
                    }
                    message.done()
                });
                *message.source_mut() = file.clone();
                new.append_or_update(message);
            }
            polib::po_file::write_to_file(&new, &path).expect("write the translation");
        }
    }
}
