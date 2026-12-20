//! Sequence membership is derived from the catalog, never stored in originals.
use crate::catalog::Catalog;
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeSet;

impl Catalog {
    pub fn select_cover(&self, path: &str) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        let (side, cover): (String, String) = tx
            .query_row(
                "SELECT s.sidecar,s.cover FROM stack s JOIN file f USING(sidecar) WHERE f.path=?",
                [path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .context("Choose a photo from a sequence")?;
        tx.execute(
            "DELETE FROM chosen_cover WHERE sidecar IN (SELECT sidecar FROM stack WHERE cover=?)",
            [&cover],
        )?;
        tx.execute("INSERT INTO chosen_cover(sidecar) VALUES(?)", [&side])?;
        tx.execute(
            "UPDATE stack SET cover=? WHERE cover=?",
            params![side, cover],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Expand only deliberate editing operations. Selection, export and printing
    /// always keep the exact file names specified by the user.
    pub fn sequence_paths(&self, paths: &[String], scope: &str) -> Result<Vec<String>> {
        if scope.is_empty() || scope == "Selection" {
            return Ok(paths.to_vec());
        }
        ensure!(matches!(scope, "Cover" | "Sequence"), "Unknown edit scope");
        let mut expanded = BTreeSet::new();
        let mut members = self.db.prepare(
            "SELECT min(f.path) FROM file source
             JOIN stack seed ON source.sidecar=seed.sidecar
             JOIN stack other ON other.cover=seed.cover
             JOIN file f ON f.sidecar=other.sidecar
             WHERE source.path=?1 AND (?2 OR other.sidecar=seed.cover)
             GROUP BY other.sidecar",
        )?;
        for path in paths {
            let group = members
                .query_map(params![path, scope == "Sequence"], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if group.is_empty() {
                expanded.insert(path.to_owned());
            } else {
                expanded.extend(group);
            }
        }
        Ok(expanded.into_iter().collect())
    }
}
