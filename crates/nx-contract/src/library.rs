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
