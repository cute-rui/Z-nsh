use crate::error::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRow {
    pub id: String,
    pub path: String,
    pub parent_id: Option<String>,
    pub mtime: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub id: String,
    pub folder_id: String,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
    pub format: String,
    pub shot_at: Option<String>,
    pub width: u32,
    pub height: u32,
    pub sha1_head: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumRow {
    pub id: String,
    pub name: String,
    pub rule_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationRow {
    pub a_id: String,
    pub b_id: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskRow {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub progress: f64,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetRow {
    pub id: String,
    pub kind: String,
    pub payload_json: String,
}

pub fn render_name(pattern: &str, stem: &str, date: &str, seq: u64) -> Result<String, Error> {
    if stem.is_empty() {
        return Err(Error::Shape);
    }
    let seq_text = seq.to_string();
    let mut out = String::new();
    let mut rest = pattern;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = match after.find('}') {
            Some(end) => end,
            None => return Err(Error::Shape),
        };
        match &after[..end] {
            "stem" => out.push_str(stem),
            "date" => out.push_str(date),
            "seq" => out.push_str(&seq_text),
            _ => return Err(Error::Shape),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn render_subdir(template: &str, date: &str, camera: &str) -> Result<String, Error> {
    if camera.is_empty() {
        return Err(Error::Shape);
    }
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = match after.find('}') {
            Some(end) => end,
            None => return Err(Error::Shape),
        };
        match &after[..end] {
            "date" => out.push_str(date),
            "camera" => out.push_str(camera),
            _ => return Err(Error::Shape),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn unique_name(name: &str, taken: &[String]) -> String {
    if !taken.iter().any(|item| item.as_str() == name) {
        return name.to_string();
    }
    let mut suffix = 2u64;
    loop {
        let candidate = format!("{name}_{suffix}");
        if !taken.iter().any(|item| item.as_str() == candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clash {
    Skip,
    Rename,
    Overwrite,
}

pub fn resolve_clash(policy: Clash, name: &str, taken: &[String]) -> Option<String> {
    if !taken.iter().any(|item| item.as_str() == name) {
        return Some(name.to_string());
    }
    match policy {
        Clash::Skip => None,
        Clash::Rename => Some(unique_name(name, taken)),
        Clash::Overwrite => Some(name.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Clash, render_name, render_subdir, resolve_clash, unique_name};
    use crate::error::Error;

    #[test]
    fn name_template_fills_tokens_and_keeps_a_collision_unique() {
        assert_eq!(
            render_name("{date}_{stem}_{seq}", "DSC", "20261210", 7),
            Ok("20261210_DSC_7".to_string())
        );
        assert_eq!(
            render_name("{stem}_{camera}", "DSC", "20261210", 7),
            Err(Error::Shape)
        );
        assert_eq!(render_name("{stem}", "", "20261210", 7), Err(Error::Shape));
        let taken = vec!["20261210_DSC_7".to_string()];
        assert_eq!(unique_name("20261210_DSC_8", &taken), "20261210_DSC_8");
        assert_eq!(unique_name("20261210_DSC_7", &taken), "20261210_DSC_7_2");
    }

    #[test]
    fn subdir_template_fills_date_and_camera() {
        assert_eq!(
            render_subdir("{date}/{camera}", "20261210", "Z8"),
            Ok("20261210/Z8".to_string())
        );
        assert_eq!(
            render_subdir("{date}/{stem}", "20261210", "Z8"),
            Err(Error::Shape)
        );
        assert_eq!(
            render_subdir("{date}/{camera}", "20261210", ""),
            Err(Error::Shape)
        );
    }

    #[test]
    fn resolve_clash_skips_renames_or_overwrites_a_taken_name() {
        let name = "DSC";
        let free = "other";
        let taken = vec![name.to_string()];
        for policy in [Clash::Skip, Clash::Rename, Clash::Overwrite] {
            assert_eq!(
                resolve_clash(policy, free, &taken),
                Some(free.to_string()),
                "{policy:?}"
            );
        }
        assert_eq!(resolve_clash(Clash::Skip, name, &taken), None);
        assert_eq!(
            resolve_clash(Clash::Overwrite, name, &taken),
            Some(name.to_string())
        );
        assert_eq!(
            resolve_clash(Clash::Rename, name, &taken),
            Some(unique_name(name, &taken))
        );
    }
}
