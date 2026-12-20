use crate::{Error, Result};
pub(crate) fn relative(path: &str) -> Result<()> {
    if path.split('/').any(|s| {
        s.is_empty()
            || s.starts_with('.')
            || s.ends_with([' ', '.'])
            || s.contains([':', '\\'])
            || s.chars().any(char::is_control)
    }) {
        return Err(Error::InvalidPath);
    }
    Ok(())
}
pub(crate) fn opaque(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
}
