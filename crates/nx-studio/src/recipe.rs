//! Export recipes deliberately omit local destinations, account data,
//! per-image geometry, ratings and identifying metadata.
use crate::{
    bounded,
    catalog::{Catalog, Filter},
    imaging::Output,
    relative,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    version: u8,
    output: Output,
    template: String,
    adjust: Value,
    style: Option<String>,
}
impl Recipe {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.version == 1 && self.adjust.is_object(),
            "Unsupported recipe"
        );
        ensure!(
            (1..=5).contains(&self.output.quality),
            "Choose JPEG quality from 1 to 5"
        );
        self.output.extension()?;
        if let Some(mark) = &self.output.credit {
            mark.validate()?;
        }
        self.output.dimensions((1000, 500))?;
        ensure!(
            self.output.proof.is_empty()
                && matches!(
                    self.output.space.as_str(),
                    "Source" | "sRGB" | "Adobe RGB" | "ProPhoto RGB" | "Display P3" | "BT.2020"
                ),
            "Choose a portable output color space"
        );
        ensure!(!self.template.is_empty(), "Choose a filename template");
        let sample_name = nx_contract::render_name(&self.template, "photo", "2026-01-01", 1)?;
        ensure!(
            !sample_name.starts_with('.') && !sample_name.contains(['/', '\\', ':', '\0']),
            "Use a filename without a directory"
        );
        nx_core::guard_document(&serde_json::to_value(self)?)?;
        let mut sample = crate::catalog::empty_document();
        self.apply(&mut sample)
    }
    fn apply(&self, doc: &mut Value) -> Result<()> {
        doc["adjust"] = self.adjust.clone();
        if let Some(id) = &self.style {
            doc["styleId"] = json!(id);
        } else {
            doc.as_object_mut()
                .context("Invalid document")?
                .remove("styleId");
        }
        nx_core::sidecar_bytes(doc)?;
        Ok(())
    }
}
pub(crate) struct Reviewed {
    recipe: Recipe,
    paths: Vec<String>,
    pub summary: Value,
}
impl Catalog {
    fn recipe_path(&self, name: &str) -> Result<PathBuf> {
        ensure!(
            !name.trim().is_empty() && !name.contains('/') && name.len() <= 120,
            "Enter a recipe name"
        );
        relative(&self.root, &format!("presets/recipes/{name}.json"))
    }
    pub(crate) fn save_recipe(
        &self,
        name: &str,
        source: &str,
        template: String,
        output: Output,
    ) -> Result<()> {
        let path = self.recipe_path(name)?;
        let (_, doc) = self.asset(source)?;
        let recipe = Recipe {
            version: 1,
            template,
            output,
            adjust: doc.get("adjust").cloned().unwrap_or_else(|| json!({})),
            style: doc["styleId"].as_str().map(str::to_owned),
        };
        recipe.validate()?;
        let parent = path.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(&serde_json::to_vec(&recipe)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(path)
            .context("Use a new recipe name")?;
        Ok(())
    }
    pub(crate) fn recipes(&self) -> Result<Vec<String>> {
        let dir = relative(&self.root, "presets/recipes")?;
        let mut names = vec![];
        if dir.is_dir() {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                if entry.file_type()?.is_file() {
                    if let Some(stem) = entry
                        .file_name()
                        .to_str()
                        .and_then(|f| f.strip_suffix(".json"))
                    {
                        if self.recipe_path(stem).is_ok() {
                            names.push(stem.to_owned())
                        }
                    }
                }
            }
        }
        names.sort();
        Ok(names)
    }
    pub(crate) fn review_recipe(
        &self,
        name: &str,
        target: &Path,
        selected: &[String],
        matching: Option<&Filter>,
    ) -> Result<Reviewed> {
        ensure!(target.is_absolute(), "Enter an absolute output directory");
        let recipe: Recipe = serde_json::from_slice(&bounded(&self.recipe_path(name)?, 1 << 20)?)?;
        recipe.validate()?;
        let paths = if let Some(filter) = matching {
            self.matching_paths(filter)?
        } else {
            selected.to_vec()
        };
        ensure!(
            !paths.is_empty() && paths.len() <= 10000,
            "Choose between 1 and 10,000 photos"
        );
        let mut verification = Sha256::new();
        serde_json::to_writer(
            &mut verification,
            &(&self.root, &paths, target, name, &recipe),
        )?;
        let summary = json!({"name":name,"target":target,"files":paths.len(),"first":paths[0],"last":paths.last(),
            "template":recipe.template,"output":recipe.output,"style":recipe.style,
            "adjustments":recipe.adjust.as_object().unwrap().keys().collect::<Vec<_>>(),
            "token":format!("{:x}",verification.finalize())});
        Ok(Reviewed {
            recipe,
            paths,
            summary,
        })
    }
    pub(crate) fn queue_recipe(
        &self,
        review: Reviewed,
        target: &Path,
        token: &str,
    ) -> Result<Vec<i64>> {
        ensure!(
            review.summary["token"] == token && review.summary["target"] == json!(target),
            "Recipe, output or selection changed. Review this batch again."
        );
        let r = review.recipe;
        self.queue_outputs(&review.paths, target, &r.template, &r.output, |job| {
            r.apply(&mut job.document)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_spans_pages_and_preserves_per_image_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let out = tempfile::tempdir()?;
        let root = dir.path();
        for i in 0..1000 {
            fs::write(root.join(format!("file-{i:04}.jpg")), b"catalog")?;
        }
        let mut db = Catalog::open(root)?;
        db.scan(|_| true)?;
        let seed = "file-0000.jpg";
        let last = "file-0999.jpg";
        db.edit(
            &[seed.into()],
            &json!({"rating":3,"author":"Example","adjust":{"exposure":1.5}}),
            "edit",
        )?;
        db.edit(
            &[last.into()],
            &json!({"rating":5,"orientation":"Rotate90"}),
            "edit",
        )?;
        let original = fs::read(root.join("file-0999.nxs"))?;
        db.save_recipe("Bright", seed, "{seq}-{stem}".into(), Output::default())?;
        assert!(db
            .save_recipe("Bright", last, "{seq}".into(), Output::default())
            .is_err());
        let saved = fs::read_to_string(db.recipe_path("Bright")?)?;
        assert!(
            !saved.contains("Example")
                && !saved.contains("rating")
                && !saved.contains(root.to_str().unwrap())
        );
        drop(db);
        let db = Catalog::open(root)?;
        assert_eq!(db.recipes()?, ["Bright"]);
        let all = Filter {
            offset: 96,
            ..Default::default()
        };
        let batch = db.review_recipe("Bright", out.path(), &[], Some(&all))?;
        let token = batch.summary["token"].as_str().unwrap().to_owned();
        assert_eq!(batch.summary["files"], 1000);
        let changed = db.review_recipe("Bright", out.path(), &[seed.into()], None)?;
        assert!(db.queue_recipe(changed, out.path(), &token).is_err());
        assert_eq!(db.jobs()?, json!([]));
        let ids = db.queue_recipe(batch, out.path(), &token)?;
        assert_eq!(ids.len(), 1000);
        let request: String =
            db.db
                .query_row("SELECT request FROM task WHERE id=?", [ids[999]], |r| {
                    r.get(0)
                })?;
        let job: crate::jobs::Export = serde_json::from_str(&request)?;
        assert_eq!(job.source, last);
        assert_eq!(job.destination, out.path().join("1000-file-0999.jpg"));
        assert_eq!(job.document["adjust"]["exposure"], 1.5);
        assert_eq!(job.document["rating"], 5);
        assert_eq!(job.document["orientation"], "Rotate90");
        assert_eq!(fs::read(root.join("file-0999.nxs"))?, original);
        Ok(())
    }
}
