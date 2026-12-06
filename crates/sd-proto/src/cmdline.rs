//! Command lines as one string (the GUI's and CLI's way to type an argv).

/// Split a command line on spaces; double quotes group words. Inside quotes
/// `\"` is a quote and `\\` a backslash; any other backslash is itself, so
/// `"C:\Program Files\x.exe"` stays a Windows path.
pub fn split_command_line(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted && matches!(chars.peek(), Some('"' | '\\')) => {
                cur.extend(chars.next());
            }
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => cur.push(c),
        }
    }
    if quoted {
        return Err("unclosed quote".into());
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    if out.is_empty() {
        return Err("type the program to run".into());
    }
    Ok(out)
}

/// The inverse of `split_command_line`: quote words that need it.
pub fn join_command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if !a.is_empty() && !a.chars().any(|c| c.is_whitespace() || c == '"') {
                return a.clone();
            }
            // Escape quotes, and backslashes only where one would otherwise
            // be read as an escape (before a quote or a backslash, or last).
            let mut q = String::from('"');
            let mut it = a.chars().peekable();
            while let Some(c) = it.next() {
                match c {
                    '"' => q.push_str("\\\""),
                    '\\' if matches!(it.peek(), None | Some('"' | '\\')) => q.push_str("\\\\"),
                    c => q.push(c),
                }
            }
            q.push('"');
            q
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_group_words_and_join_undoes_split() {
        let argv = split_command_line(r#"df -h "/mnt/my disk" "say \"hi\"""#).unwrap();
        assert_eq!(argv, vec!["df", "-h", "/mnt/my disk", "say \"hi\""]);
        assert_eq!(split_command_line(&join_command_line(&argv)).unwrap(), argv);
        assert!(split_command_line("  ").is_err());
        assert!(split_command_line("a \"b").is_err());
    }

    #[test]
    fn windows_paths_keep_their_backslashes() {
        let argv = split_command_line(r#""C:\Program Files\x.exe" C:\tmp "a\\b" "end\\""#).unwrap();
        assert_eq!(
            argv,
            vec![r"C:\Program Files\x.exe", r"C:\tmp", r"a\b", r"end\"]
        );
        let line = join_command_line(&argv);
        assert!(line.starts_with(r#""C:\Program Files\x.exe""#), "{line}");
        assert_eq!(split_command_line(&line).unwrap(), argv);
        for odd in [r"a\", r"\\", r#"x\"y"#, r#"""#, "", r"a\\b"] {
            let v = vec![odd.to_string(), "z w".into()];
            assert_eq!(
                split_command_line(&join_command_line(&v)).unwrap(),
                v,
                "{odd:?}"
            );
        }
    }
}
