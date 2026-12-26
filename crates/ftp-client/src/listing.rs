//! What is in a folder. MLSD answers in a form that is made for programs; LIST
//! prints a table made for people, and every kind of server prints its own.

use chrono::{DateTime, Datelike, NaiveDate, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    /// Only files have one.
    pub size: Option<u64>,
    /// Seconds since 1970 in UTC.
    pub modified: Option<i64>,
    /// The lower twelve bits of a Unix mode.
    pub permissions: Option<u32>,
    pub link_target: Option<String>,
}

/// An entry of LIST. Its time is the one on the clock of the server.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub entry: Entry,
    /// There is a time of day and not only a date.
    pub exact: bool,
}

/// The time in `20261224153000` or `20261224153000.123`, as MLSD and MDTM write it.
pub(crate) fn parse_time(text: &str) -> Option<i64> {
    let digits = text.trim().split('.').next()?;
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let part = |from: usize, to: usize| digits[from..to].parse::<u32>().ok();
    seconds(part(0, 4)?, part(4, 6)?, part(6, 8)?, part(8, 10)?, part(10, 12)?, part(12, 14)?.min(59))
}

pub(crate) fn format_time(seconds: i64) -> Option<String> {
    let time = DateTime::<Utc>::from_timestamp(seconds, 0).filter(|time| (1..=9999).contains(&time.year()))?;
    Some(time.format("%Y%m%d%H%M%S").to_string())
}

fn seconds(year: u32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Option<i64> {
    let date = NaiveDate::from_ymd_opt(i32::try_from(year).ok()?, month, day)?;
    Some(date.and_hms_opt(hour, minute, second)?.and_utc().timestamp())
}

/// A name as an entry of a folder: never a path, so that nothing outside of the
/// folder can be meant, and not the folder itself.
fn plain(name: &str) -> Option<String> {
    let name = name.rsplit('/').next()?;
    (!name.is_empty() && name != "." && name != ".." && !name.contains('\0')).then(|| name.to_owned())
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = String> + '_ {
    bytes.split(|byte| *byte == b'\n').map(|line| String::from_utf8_lossy(line).trim_end_matches('\r').to_owned()).filter(|line| !line.is_empty())
}

pub(crate) fn parse_mlsd(bytes: &[u8]) -> Vec<Entry> {
    lines(bytes).filter_map(|line| facts(&line).filter(|(_, itself)| !itself).and_then(|(mut entry, _)| {
        entry.name = plain(&entry.name)?;
        Some(entry)
    })).collect()
}

/// `type=file;size=5;modify=20261224153000; name`, and whether it is the listed
/// folder itself or the one above it.
pub(crate) fn facts(line: &str) -> Option<(Entry, bool)> {
    // A link may lead to a name with spaces, although no fact should have any.
    let (facts, name) = match line.split_once(' ')? {
        found if found.0.is_empty() || found.0.ends_with(';') => found,
        found => line.split_once("; ").unwrap_or(found),
    };
    let mut entry = Entry { name: name.to_owned(), kind: Kind::File, size: None, modified: None, permissions: None, link_target: None };
    let mut itself = false;
    for fact in facts.split(';').filter(|fact| !fact.is_empty()) {
        let (key, value) = fact.split_once('=')?;
        match key.to_ascii_lowercase().as_str() {
            "type" => {
                let kind = value.to_ascii_lowercase();
                itself = kind == "cdir" || kind == "pdir";
                entry.kind = match kind.as_str() {
                    "file" => Kind::File,
                    "dir" | "cdir" | "pdir" => Kind::Directory,
                    // OS.unix=slink:/where/it/leads
                    _ if kind.starts_with("os.unix=slink") || kind.starts_with("os.unix=symlink") => {
                        entry.link_target = value.split_once(':').map(|(_, target)| target.to_owned()).filter(|target| !target.is_empty());
                        Kind::Symlink
                    }
                    _ => Kind::Other,
                };
            }
            "size" => entry.size = value.parse().ok(),
            "modify" => entry.modified = parse_time(value),
            "unix.mode" => entry.permissions = u32::from_str_radix(value, 8).ok().map(|mode| mode & 0o7777),
            _ => {}
        }
    }
    if entry.kind != Kind::File { entry.size = None; }
    Some((entry, itself))
}

/// `now` settles which year is meant when only the time is given.
pub(crate) fn parse_list(bytes: &[u8], now: i64) -> Vec<Listed> {
    lines(bytes).filter_map(|line| {
        let mut listed = match line.as_bytes()[0] {
            b'+' => packed(&line)?,
            b'0'..=b'9' => windows(&line)?,
            _ => unix(&line, now)?,
        };
        listed.entry.name = plain(&listed.entry.name)?;
        Some(listed)
    }).collect()
}

/// The words of a line and where each one ends.
fn words(line: &str) -> Vec<(&str, usize)> {
    line.split_ascii_whitespace().map(|word| (word, word.as_ptr() as usize - line.as_ptr() as usize + word.len())).collect()
}

/// `-rw-r--r--   1 me   users   1234 Dec 24 15:30 my file`. Servers leave out
/// the group or the owner or write names with spaces there, so the date is what
/// is looked for: before it is the size, after it is the name.
fn unix(line: &str, now: i64) -> Option<Listed> {
    let kind = match line.as_bytes()[0] {
        b'-' => Kind::File,
        b'd' => Kind::Directory,
        b'l' => Kind::Symlink,
        b'b' | b'c' | b'p' | b's' => Kind::Other,
        _ => return None,
    };
    let words = words(line);
    let permissions = words.first().and_then(|(word, _)| mode(word));
    let dated = (2..words.len()).find_map(|at| {
        words[at - 1].0.trim_end_matches(',').parse::<u64>().ok()?;
        date(&words[at..], now).map(|(modified, exact, used)| (at - 1, at + used, Some(modified), exact))
    });
    // With a month in an unknown language the usual number of columns has to do.
    let (size, last, modified, exact) = dated.or_else(|| (permissions.is_some() && words.len() > 8).then_some((4, 8, None, false)))?;
    let after = line[words[last - 1].1..].strip_prefix(' ').filter(|name| !name.is_empty())?;
    let (name, link_target) = match (kind, after.split_once(" -> ")) {
        (Kind::Symlink, Some((name, target))) => (name, Some(target.to_owned())),
        _ => (after, None),
    };
    let size = if kind == Kind::File { words[size].0.parse().ok() } else { None };
    Some(Listed { entry: Entry { name: name.to_owned(), kind, size, modified, permissions, link_target }, exact })
}

/// `drwxr-sr-t`, perhaps with a sign for further rules behind it.
fn mode(word: &str) -> Option<u32> {
    let signs = word.as_bytes();
    if signs.len() < 10 { return None; }
    let mut mode = 0;
    for (at, sign) in signs[1..10].iter().enumerate() {
        let (bit, special) = (0o400 >> at, 0o4000 >> (at / 3));
        mode |= match (at % 3, sign) {
            (_, b'-') => 0,
            (0, b'r') | (1, b'w') | (2, b'x') => bit,
            (2, b's' | b't') => bit | special,
            (2, b'S' | b'T') => special,
            _ => return None,
        };
    }
    Some(mode)
}

/// The date at the beginning of `words`: when it is, whether it has a time of
/// day, and how many words it takes.
fn date(words: &[(&str, usize)], now: i64) -> Option<(i64, bool, usize)> {
    let word = |at: usize| words.get(at).map(|(word, _)| *word);
    if let Some((year, month, day)) = numbers(word(0)?, '-').filter(|(year, ..)| *year > 999) {
        let (hour, minute) = clock(word(1)?)?;
        // `ls --full-time` adds the time zone.
        let zone = word(2).filter(|zone| zone.len() == 5 && zone.starts_with(['+', '-'])).and_then(|zone| zone[1..].parse::<i64>().ok().map(|n| (n / 100 * 3600 + n % 100 * 60) * if zone.starts_with('-') { -1 } else { 1 }));
        let time = seconds(year, month, day, hour, minute, 0)?;
        return Some((time - zone.unwrap_or(0), true, if zone.is_some() { 3 } else { 2 }));
    }
    let (month_word, day_word) = if word(0)?.as_bytes()[0].is_ascii_digit() { (word(1)?, word(0)?) } else { (word(0)?, word(1)?) };
    let (month, day) = (month(month_word)?, day_word.trim_end_matches(['.', ',']).parse().ok()?);
    let last = word(2)?;
    if let Some((hour, minute)) = clock(last) {
        // Without a year it is within the last months; a day more for clocks that are ahead.
        let year = u32::try_from(DateTime::<Utc>::from_timestamp(now, 0)?.year()).ok()?;
        let this = seconds(year, month, day, hour, minute, 0).filter(|time| *time <= now + 86_400);
        return Some((this.or_else(|| seconds(year - 1, month, day, hour, minute, 0))?, true, 3));
    }
    let year = last.parse().ok().filter(|year| (1900..10_000).contains(year))?;
    Some((seconds(year, month, day, 0, 0, 0)?, false, 3))
}

/// Servers may write the month in the language of their system.
fn month(word: &str) -> Option<u32> {
    const NAMES: [&[&str]; 12] = [
        &["jan", "янв"], &["feb", "fév", "фев"], &["mar", "mär", "mrz", "мар"], &["apr", "avr", "апр"], &["may", "mai", "май", "мая"], &["jun", "juin", "июн"],
        &["jul", "juil", "июл"], &["aug", "aoû", "авг"], &["sep", "сен"], &["oct", "okt", "окт"], &["nov", "ноя"], &["dec", "dez", "déc", "дек"],
    ];
    let word = word.to_lowercase();
    if word.chars().count() > 9 { return None; }
    (1..).zip(NAMES).find(|(_, names)| names.iter().any(|name| word.starts_with(name))).map(|(month, _)| month)
}

/// `15:30`, `15:30:59`, `03:30PM`.
fn clock(word: &str) -> Option<(u32, u32)> {
    let upper = word.to_ascii_uppercase();
    let (digits, half) = match upper.strip_suffix("PM") {
        Some(digits) => (digits, Some(12)),
        None => upper.strip_suffix("AM").map_or((upper.as_str(), None), |digits| (digits, Some(0))),
    };
    let mut parts = digits.split(':');
    let (hour, minute) = (parts.next()?.parse::<u32>().ok()?, parts.next()?.parse::<u32>().ok()?);
    let hour = half.map_or(hour, |half| hour % 12 + half);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn numbers(word: &str, sign: char) -> Option<(u32, u32, u32)> {
    let mut parts = word.split(sign).map(|part| part.parse::<u32>().ok());
    let found = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(found)
}

/// `12-24-26  03:30PM       <DIR>          My Folder` and
/// `12-24-2026  15:30                  1234 my file.txt`.
fn windows(line: &str) -> Option<Listed> {
    let words = words(line);
    let (day, time, what) = (words.first()?.0, words.get(1)?.0, words.get(2)?);
    let (year, month, day) = match (numbers(day, '-').or_else(|| numbers(day, '/')), numbers(day, '.')) {
        (Some((year, month, day)), _) if year > 999 => (year, month, day),
        (Some((month, day, year)), _) | (None, Some((day, month, year))) => (year, month, day),
        _ => return None,
    };
    let year = match year { 0..=69 => year + 2000, 70..=99 => year + 1900, _ => year };
    let (hour, minute) = clock(time)?;
    let kind = match what.0 {
        "<DIR>" | "<JUNCTION>" | "<SYMLINKD>" => Kind::Directory,
        "<SYMLINK>" => Kind::Symlink,
        _ => Kind::File,
    };
    let size = if kind == Kind::File { Some(what.0.replace(',', "").parse().ok()?) } else { None };
    let after = &line[what.1..];
    // The name begins at a fixed column, and may itself begin with spaces.
    let gap = if kind == Kind::File { " " } else { "          " };
    let name = after.strip_prefix(gap).unwrap_or_else(|| after.trim_start());
    let modified = seconds(year, month, day, hour, minute, 0);
    Some(Listed { entry: Entry { name: name.to_owned(), kind, size, modified, permissions: None, link_target: None }, exact: modified.is_some() })
}

/// `+i8388621.29609,m824255902,/,\tdev`: a short form some old servers use.
fn packed(line: &str) -> Option<Listed> {
    let (facts, name) = line[1..].split_once('\t')?;
    let mut entry = Entry { name: name.to_owned(), kind: Kind::Other, size: None, modified: None, permissions: None, link_target: None };
    for fact in facts.split(',').filter(|fact| fact.is_ascii() && !fact.is_empty()) {
        match fact.split_at(1) {
            ("/", _) => entry.kind = Kind::Directory,
            ("r", _) if entry.kind != Kind::Directory => entry.kind = Kind::File,
            ("s", size) => entry.size = size.parse().ok(),
            ("m", time) => entry.modified = time.parse().ok(),
            ("u", mode) => entry.permissions = mode.strip_prefix('p').and_then(|mode| u32::from_str_radix(mode, 8).ok()),
            _ => {}
        }
    }
    if entry.kind != Kind::File { entry.size = None; }
    // These times are in UTC already.
    Some(Listed { entry, exact: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 25 December 2026, noon.
    const NOW: i64 = 1_798_200_000;

    fn at(text: &str) -> Option<i64> { Some(parse_time(text).unwrap()) }
    fn list(text: &str) -> Vec<Entry> { parse_list(text.as_bytes(), NOW).into_iter().map(|listed| listed.entry).collect() }
    fn one(line: &str) -> Entry {
        let mut found = list(line);
        assert_eq!(found.len(), 1, "{line}");
        found.remove(0)
    }
    fn file(name: &str, size: u64, modified: Option<i64>, permissions: Option<u32>) -> Entry {
        Entry { name: name.into(), kind: Kind::File, size: Some(size), modified, permissions, link_target: None }
    }
    fn folder(name: &str, modified: Option<i64>, permissions: Option<u32>) -> Entry {
        Entry { name: name.into(), kind: Kind::Directory, size: None, modified, permissions, link_target: None }
    }

    #[test]
    fn times_are_utc_and_go_both_ways() {
        assert_eq!(parse_time("20261225120000"), Some(NOW));
        assert_eq!(parse_time("20261225120000.123\r\n"), Some(NOW));
        assert_eq!(format_time(NOW).as_deref(), Some("20261225120000"));
        assert_eq!(parse_time("19700101000000"), Some(0));
        assert!(parse_time("20240229235960").is_some(), "a leap second");
        for wrong in ["", "2026", "20261325120000", "20230229000000", "2026122512000x", "２０２６"] { assert_eq!(parse_time(wrong), None, "{wrong}"); }
        assert_eq!(format_time(i64::MAX), None);
    }

    #[test]
    fn a_unix_listing_is_read() {
        let found = list(concat!(
            "total 24\r\n",
            "drwxr-xr-x   5 me users 4096 Dec 24 15:30 .\r\n",
            "drwxr-xr-x   5 me users 4096 Dec 24 15:30 ..\r\n",
            "drwxr-xr-x   5 me users 4096 Dec 24 15:30 photos\r\n",
            "-rw-r--r--   1 me users 5368709120 Jan  2  2019 backup.tar\r\n",
            "-rwsr-x--T+  1 me Domain Users 12 Dec  1 01:02 with  two spaces \r\n",
        ));
        assert_eq!(found, [
            folder("photos", at("20261224153000"), Some(0o755)),
            file("backup.tar", 5_368_709_120, at("20190102000000"), Some(0o644)),
            file("with  two spaces ", 12, at("20261201010200"), Some(0o5750)),
        ]);
    }

    #[test]
    fn a_time_without_a_year_is_never_in_the_future() {
        assert_eq!(one("-rw-r--r-- 1 a b 1 Dec 26 10:00 f").modified, at("20261226100000"), "a clock that is ahead");
        assert_eq!(one("-rw-r--r-- 1 a b 1 Dec 28 10:00 f").modified, at("20251228100000"));
        assert_eq!(one("-rw-r--r-- 1 a b 1 Jul  1 10:00 f").modified, at("20260701100000"));
        assert_eq!(one("-rw-r--r-- 1 a b 1 Feb 29 10:00 f"), file("f", 1, None, Some(0o644)), "there was none");
    }

    #[test]
    fn missing_and_odd_columns_do_not_matter() {
        assert_eq!(one("-rw-r--r--   1 owner    1234 Dec 24 15:30 no group"), file("no group", 1234, at("20261224153000"), Some(0o644)));
        assert_eq!(one("-rw-r--r-- 1 may 12 1234 Dec 24 15:30 f"), file("f", 1234, at("20261224153000"), Some(0o644)));
        assert_eq!(one("-rw-r--r-- 1 a b 1234 24 Dec 15:30 day first"), file("day first", 1234, at("20261224153000"), Some(0o644)));
        assert_eq!(one("-rw-r--r-- 1 a b 1234 2026-12-24 15:30 iso"), file("iso", 1234, at("20261224153000"), Some(0o644)));
        assert_eq!(one("-rw-r--r-- 1 a b 1234 2026-12-24 15:30:00.000000000 +0300 full"), file("full", 1234, at("20261224123000"), Some(0o644)));
        assert_eq!(one("d [R----F--] supervisor            512       Jan 16 18:53    login").kind, Kind::Directory);
        assert_eq!(one("crw-rw---- 1 root tty 4, 64 Dec 24 15:30 ttyS0"), Entry { name: "ttyS0".into(), kind: Kind::Other, size: None, modified: at("20261224153000"), permissions: Some(0o660), link_target: None });
        assert_eq!(one("-rw-r--r-- 1 a b 7 Dec 24 15:30 7 Jan 1 2020 report"), file("7 Jan 1 2020 report", 7, at("20261224153000"), Some(0o644)));
    }

    #[test]
    fn months_in_other_languages_are_known_and_unknown_ones_lose_only_the_date() {
        assert_eq!(one("-rw-r--r-- 1 a b 5 дек 24 15:30 файл с пробелом"), file("файл с пробелом", 5, at("20261224153000"), Some(0o644)));
        assert_eq!(one("-rw-r--r-- 1 a b 5 24 déc. 2025 f").modified, at("20251224000000"));
        assert_eq!(one("-rw-r--r-- 1 a b 5 joulu 24 15:30 my file"), file("my file", 5, None, Some(0o644)));
    }

    #[test]
    fn symlinks_say_where_they_lead() {
        let link = one("lrwxrwxrwx 1 a b 11 Dec 24 15:30 a link -> ../some where");
        assert_eq!((link.kind, link.name.as_str(), link.link_target.as_deref(), link.size), (Kind::Symlink, "a link", Some("../some where"), None));
        assert_eq!(one("-rw-r--r-- 1 a b 1 Dec 24 15:30 a -> b").name, "a -> b");
    }

    #[test]
    fn a_windows_listing_is_read_with_both_forms_of_the_date() {
        let found = list(concat!(
            "02-29-20  12:05AM       <DIR>          Program Files\r\n",
            "12-24-26  03:30PM                 1234 my file.txt\r\n",
            "12-24-2026  12:05PM                    0  leading space\r\n",
            "12-24-98  15:30            5368709120 old\r\n",
            "2026-12-24  15:30       <DIR>          iso\r\n",
            "24.12.2026  15:30       <JUNCTION>     j\r\n",
        ));
        assert_eq!(found, [
            folder("Program Files", at("20200229000500"), None),
            file("my file.txt", 1234, at("20261224153000"), None),
            file(" leading space", 0, at("20261224120500"), None),
            file("old", 5_368_709_120, at("19981224153000"), None),
            folder("iso", at("20261224153000"), None),
            folder("j", at("20261224153000"), None),
        ]);
    }

    #[test]
    fn packed_lines_are_read() {
        assert_eq!(list("+i8388621.29609,m824255902,/,\tdev\r\n+i8388621.44468,m839956783,r,s10376,up644,\tRFC EPLF\r\n"), [
            folder("dev", Some(824_255_902), None),
            file("RFC EPLF", 10_376, Some(839_956_783), Some(0o644)),
        ]);
    }

    #[test]
    fn mlsd_is_read_with_and_without_the_usual_facts() {
        let found = parse_mlsd(concat!(
            "type=cdir;modify=20261224153000; /home/me\r\n",
            "type=pdir;modify=20261224153000; ..\r\n",
            "Type=File;Size=1234;Modify=20261224153000.5;UNIX.mode=0644;perm=r;  begins with a space\r\n",
            "type=dir;sizd=4096;modify=20261224153000;UNIX.mode=040755; folder; with a semicolon\r\n",
            "type=OS.unix=slink:/etc/passwd;size=11; link\r\n",
            "type=OS.unix=slink;size=11; nowhere\r\n",
            "type=OS.unix=chr-13/29; device\r\n",
            "size=3; no type\r\n",
            " no facts\r\n",
            "nonsense\r\n",
        ).as_bytes());
        assert_eq!(found, [
            file(" begins with a space", 1234, at("20261224153000"), Some(0o644)),
            folder("folder; with a semicolon", at("20261224153000"), Some(0o755)),
            Entry { link_target: Some("/etc/passwd".into()), kind: Kind::Symlink, ..folder("link", None, None) },
            Entry { kind: Kind::Symlink, ..folder("nowhere", None, None) },
            Entry { kind: Kind::Other, ..folder("device", None, None) },
            file("no type", 3, None, None),
            Entry { size: None, ..file("no facts", 0, None, None) },
        ]);
    }

    #[test]
    fn a_name_never_leads_out_of_the_folder() {
        let names = |found: Vec<Entry>| found.into_iter().map(|entry| entry.name).collect::<Vec<_>>();
        assert_eq!(names(parse_mlsd(b"type=file; /home/me/full path\r\ntype=file; ../../evil\r\ntype=dir; a/..\r\ntype=dir; ../\r\ntype=file; a\0b\r\n")), ["full path", "evil"]);
        assert_eq!(names(list("-rw-r--r-- 1 a b 1 Dec 24 15:30 ../x\r\n-rw-r--r-- 1 a b 1 Dec 24 15:30 /\r\n")), ["x"]);
    }

    #[test]
    fn nonsense_from_the_server_is_skipped_without_a_panic() {
        for line in ["-", "d", "l -> ", "+", "+\t", "+é,\tx", "0", "12-24-26", "12-24-26 25:00 1 x", "12-24-26 é", "-rw-r--r-- 1 a b 1 Dec 24", "-rw-r--r-- 1 a b 1 Dec 24 15:30", "-rw-r--r-- 1 a b 1 Dec 24 15:30 ", "дек", "-é é é 1 é é é", "99-99-9999 00:00 <DIR>", "-rwxrwxrwé 1 a b 1 Dec 24 15:30 x", "99999999999-1-1 1:1 5 x"] {
            let _ = list(line);
            let _ = parse_mlsd(line.as_bytes());
        }
        assert_eq!(list("99-99-2026 00:00 5 x")[0].modified, None);
        let _ = parse_list(&(0..=255).collect::<Vec<u8>>(), i64::MIN);
    }
}
