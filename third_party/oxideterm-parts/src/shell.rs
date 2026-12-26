// Copyright (C) 2026 AnalyseDeCircuit
// SPDX-License-Identifier: GPL-3.0-only

use std::fmt::Write as _;

/// Quote one value for use as a single POSIX shell argument.
pub fn shell_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(shell_quoted_len(value));
    push_shell_quoted(&mut quoted, value);
    quoted
}

pub fn shell_quoted_len(value: &str) -> usize {
    value.len() + 2 + 4 * value.bytes().filter(|&byte| byte == b'\'').count()
}

pub fn push_shell_quoted(out: &mut String, value: &str) {
    out.push('\'');
    for (index, part) in value.split('\'').enumerate() {
        if index != 0 {
            out.push_str("'\"'\"'");
        }
        out.push_str(part);
    }
    out.push('\'');
}

/// Run a generated Unix probe with a stable POSIX parser instead of the
/// account's interactive login shell, which may be Fish, Csh, Tcsh, or Nushell.
pub fn posix_shell_command(script: &str) -> String {
    format!("/bin/sh -c {}", shell_quote(script))
}

const ENCODED_POSIX_PREFIX: &str = "/bin/sh -c 'eval \"$(printf \"%b\" \"$1\")\"' oxide '";

/// Carry a script containing dynamic values through the account shell without
/// relying on its quoting rules (e.g. Fish interprets \\' inside single quotes).
pub fn encoded_posix_shell_command(script: &str) -> String {
    fn literal(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-')
    }
    let size = script.len() + 4 * script.bytes().filter(|&byte| !literal(byte)).count();
    let mut line = String::with_capacity(ENCODED_POSIX_PREFIX.len() + size + 1);
    line.push_str(ENCODED_POSIX_PREFIX);
    for byte in script.bytes() {
        if literal(byte) {
            line.push(char::from(byte));
        } else {
            // POSIX printf %b decodes \0ooo. The outer argument contains no
            // quotes or backslash escapes that Fish treats specially.
            write!(line, "\\0{byte:03o}").expect("writing to a String is infallible");
        }
    }
    line.push('\'');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded_posix_script(line: &str) -> String {
        if let Some(data) = line
            .strip_prefix(ENCODED_POSIX_PREFIX)
            .and_then(|data| data.strip_suffix('\''))
        {
            let mut rest = data.as_bytes();
            let mut bytes = Vec::new();
            while let Some((&head, tail)) = rest.split_first() {
                if head == b'\\' {
                    assert_eq!(tail[0], b'0');
                    let digits = std::str::from_utf8(&tail[1..4]).unwrap();
                    bytes.push(u8::from_str_radix(digits, 8).unwrap());
                    rest = &tail[4..];
                } else {
                    bytes.push(head);
                    rest = tail;
                }
            }
            return String::from_utf8(bytes).unwrap();
        }
        line.strip_prefix("/bin/sh -c '")
            .and_then(|body| body.strip_suffix('\''))
            .expect("posix wrapper")
            .replace("'\"'\"'", "'")
    }

    #[test]
    fn a_script_survives_the_account_shell() {
        let script = "printf '%s\\n' \"it's \\\\ ok\"\necho \u{e9}";
        assert_eq!(decoded_posix_script(&encoded_posix_shell_command(script)), script);
        assert_eq!(decoded_posix_script(&posix_shell_command(script)), script);
    }
}
