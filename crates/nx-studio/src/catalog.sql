CREATE TABLE IF NOT EXISTS folder(
  id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE,
  parent_id INTEGER REFERENCES folder(id), mtime INTEGER NOT NULL,
  favorite INTEGER NOT NULL DEFAULT 0, generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS file(
  id INTEGER PRIMARY KEY, folder_id INTEGER NOT NULL REFERENCES folder(id),
  path TEXT NOT NULL UNIQUE, name TEXT NOT NULL, stem TEXT NOT NULL,
  size INTEGER NOT NULL, mtime INTEGER NOT NULL, format TEXT NOT NULL,
  shot_at TEXT, width INTEGER, height INTEGER, sha1_head TEXT,
  camera TEXT, lens TEXT, iso INTEGER, shutter REAL, focal REAL, exif TEXT NOT NULL,
  sidecar TEXT NOT NULL, sidecar_mtime INTEGER NOT NULL, document TEXT NOT NULL,
  rating INTEGER, label INTEGER, protected INTEGER, iptc INTEGER,
  generation INTEGER NOT NULL, problem TEXT
);
CREATE INDEX IF NOT EXISTS file_stem ON file(folder_id,stem);
CREATE INDEX IF NOT EXISTS file_sidecar ON file(sidecar);
CREATE INDEX IF NOT EXISTS file_name ON file(name COLLATE NOCASE,path);
CREATE INDEX IF NOT EXISTS file_rating ON file(rating,label,protected);
CREATE TABLE IF NOT EXISTS album(id INTEGER PRIMARY KEY,name TEXT NOT NULL UNIQUE,rule_json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS relation(a_id INTEGER,b_id INTEGER,kind TEXT,PRIMARY KEY(a_id,b_id,kind));
CREATE TABLE IF NOT EXISTS task(id INTEGER PRIMARY KEY,kind TEXT,state TEXT,progress INTEGER,error_code TEXT,request TEXT);
CREATE TABLE IF NOT EXISTS preset(id INTEGER PRIMARY KEY,kind TEXT,payload_json TEXT);
CREATE TABLE IF NOT EXISTS event_log(id INTEGER PRIMARY KEY,kind TEXT,path TEXT,created_at INTEGER DEFAULT(unixepoch()));
CREATE TABLE IF NOT EXISTS history(id INTEGER PRIMARY KEY,sidecar TEXT,before_doc TEXT,after_doc TEXT,applied INTEGER DEFAULT 1);
CREATE INDEX IF NOT EXISTS history_file ON history(sidecar,id);
CREATE TABLE IF NOT EXISTS pending(sidecar TEXT PRIMARY KEY, expected TEXT NOT NULL, target TEXT NOT NULL, history_id INTEGER, action TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS cache(path TEXT,edge INTEGER,key TEXT,bytes INTEGER,used INTEGER,PRIMARY KEY(path,edge));
CREATE TABLE IF NOT EXISTS option(name TEXT PRIMARY KEY,value INTEGER);
PRAGMA user_version=1;
