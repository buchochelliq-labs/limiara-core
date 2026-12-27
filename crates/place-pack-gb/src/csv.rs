//! One line of comma-separated values. The source has no line breaks inside
//! its values, so a quote left open is an error.

/// The values of `line`, or `None` when its quotes do not match.
pub fn values(line: &str) -> Option<Vec<String>> {
    let mut values = Vec::new();
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if value.is_empty() => quoted = true,
            '"' => return None,
            ',' if !quoted => values.push(std::mem::take(&mut value)),
            c => value.push(c),
        }
    }
    values.push(value);
    (!quoted).then_some(values)
}

#[cfg(test)]
mod tests {
    use super::values;

    #[test]
    fn values_may_be_quoted() {
        let row = |line| values(line).unwrap_or_default();
        assert_eq!(row("a,,b"), ["a", "", "b"]);
        assert_eq!(row(r#""a, b","say ""x""",c"#), ["a, b", r#"say "x""#, "c"]);
        assert_eq!(values(r#"a,"b"#), None);
        assert_eq!(values(r#"a"b,c"#), None);
    }
}
