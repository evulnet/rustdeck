//! Command lines as one string (the GUI's and CLI's way to type an argv).

/// Split a command line on spaces; double quotes group words (`\"` is a quote).
pub fn split_command_line(s: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if quoted => match chars.next() {
                Some(n) => cur.push(n),
                None => cur.push('\\'),
            },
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
                a.clone()
            } else {
                format!("\"{}\"", a.replace('\\', "\\\\").replace('"', "\\\""))
            }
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
}
