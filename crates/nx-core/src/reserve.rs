pub fn write_leaves_reserve(free: u64, write: u64, reserve: u64) -> bool {
    let remaining = free.saturating_sub(write);
    write <= free && remaining >= reserve
}

pub fn escape_arg(arg: &str) -> String {
    if !arg.contains(' ') && !arg.contains('"') && !arg.contains('\\') {
        return arg.to_string();
    }
    let mut quoted = String::from("\"");
    for ch in arg.chars() {
        if ch == '"' || ch == '\\' {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::escape_arg;

    #[test]
    fn escape_arg_quotes_space_and_quote() {
        let cases = [
            ("plain", "plain"),
            ("a b", "\"a b\""),
            ("a\"b", "\"a\\\"b\""),
            ("", ""),
        ];
        for (arg, want) in cases {
            assert_eq!(escape_arg(arg), want, "arg={arg}");
        }
    }
}
