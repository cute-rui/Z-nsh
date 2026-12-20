-- Stacks are a local display preference. Sidecar paths identify exposures.
CREATE TABLE stack (
  sidecar TEXT PRIMARY KEY,
  cover TEXT NOT NULL,
  members INTEGER NOT NULL CHECK(members >= 2)
);
CREATE INDEX stack_cover ON stack(cover);
CREATE TABLE chosen_cover (sidecar TEXT PRIMARY KEY);
CREATE INDEX relation_reverse ON relation(b_id,kind);
CREATE INDEX file_shots ON file(folder_id,camera,shot_at);
PRAGMA user_version=2;
