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

pub fn redact_secrets(text: &str) -> String {
    const KEYS: [&str; 11] = [
        "password=",
        "token=",
        "secret=",
        "passphrase=",
        "authorization: ",
        "x-amz-signature=",
        "recovery=",
        "bearer ",
        "basic ",
        "age-secret-key-",
        "private_key=",
    ];
    let mut redacted = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let mut found: Option<(usize, &str)> = None;
        let lower = rest.to_ascii_lowercase();
        for key in KEYS {
            if let Some(at) = lower.find(key) {
                match found {
                    Some((pos, _)) if at < pos => found = Some((at, key)),
                    None => found = Some((at, key)),
                    _ => {}
                }
            }
        }
        let Some((at, key)) = found else {
            break;
        };
        redacted.push_str(&rest[..at]);
        redacted.push_str(&rest[at..at + key.len()]);
        redacted.push_str("***");
        let after_key = &rest[at + key.len()..];
        let value_end = if key == "authorization: " {
            after_key.find(['\r', '\n'])
        } else {
            after_key.find(char::is_whitespace)
        }
        .unwrap_or(after_key.len());
        rest = &after_key[value_end..];
    }
    redacted.push_str(rest);
    redacted
}

#[cfg(test)]
mod tests {
    use super::{escape_arg, redact_secrets};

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

    #[test]
    fn redact_secrets_hides_password_and_token() {
        let cases = [
            ("password=secret", "password=***"),
            ("Authorization: Bearer value", "Authorization: ***"),
            ("X-Amz-Signature=secret", "X-Amz-Signature=***"),
            ("AGE-SECRET-KEY-1ABC", "AGE-SECRET-KEY-***"),
            ("token=abc more", "token=*** more"),
            ("plain", "plain"),
            (
                "password=secret token=abc more",
                "password=*** token=*** more",
            ),
        ];
        for (text, want) in cases {
            assert_eq!(redact_secrets(text), want, "text={text}");
        }
    }
}
