//! Which file names can appear on a Windows drive, and paths made of them.

use percent_encoding::percent_decode_str;

/// Whether Windows can show and open a file called `name`.
pub fn showable(name: &str) -> bool {
    if name.is_empty() || name.encode_utf16().count() > 255 || name.ends_with(['.', ' ']) {
        return false;
    }
    // U+FFFD stands for bytes that were not text, so such a name leads nowhere.
    if name.chars().any(|c| c.is_control() || "<>:\"/\\|?*\u{fffd}".contains(c)) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    let number = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).unwrap_or_default();
    let mut number = number.chars();
    !(matches!(number.next(), Some('1'..='9' | '¹' | '²' | '³')) && number.next().is_none())
}

/// The names in an undecoded URL path; `None` when one of them cannot exist on
/// the drive. `.` and `..` are refused too, so nothing can climb out of the folder.
pub fn decode(path: &str) -> Option<Vec<String>> {
    path.split('/')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let name = percent_decode_str(part).decode_utf8().ok()?;
            showable(&name).then(|| name.into_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_windows_cannot_use_are_recognised() {
        for good in ["a", ".profile", "отчёт.txt", "a b", "console", "com10", "COM", "nul_", "%"] {
            assert!(showable(good), "{good:?}");
        }
        let long = "x".repeat(256);
        for bad in
            ["", ".", "..", "a.", "a ", "a:b", "a\\b", "a/b", "what?", "a\nb", "nul", "Con.txt", "lpt1", "x\u{fffd}", &long]
        {
            assert!(!showable(bad), "{bad:?}");
        }
    }

    #[test]
    fn paths_cannot_climb() {
        assert_eq!(decode("/a//b%20c/").unwrap(), ["a", "b c"]);
        assert!(decode("/").unwrap().is_empty());
        for bad in ["/..", "/a/../b", "/%2e%2e/x", "/.%2E", "/a%2f..%2fb", "/..%5cx", "/C%3a", "/a%00", "/%ff", "/."] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }
}
