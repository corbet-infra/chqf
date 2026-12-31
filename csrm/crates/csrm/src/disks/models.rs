//! The model files, who still names each, and what follows it. The successor is a judgement of a person and stands in the
//! rules: same maker, same purpose, about the same memory.

use super::{matches, rules};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// A smaller file beside a model (a template, a note) is no model.
const SMALLEST: u64 = 100 * 1024 * 1024;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Model {
    /// The path below the store, without the part number of a model that is split into files.
    pub name: String,
    pub bytes: u64,
    /// The settings and scripts that name it.
    pub named_by: Vec<String>,
    pub successor: Option<String>,
}

/// `x-00002-of-00005.gguf` -> `x.gguf`: the parts are one model.
fn whole(name: &str) -> String {
    let number = |t: &str| t.len() == 5 && t.bytes().all(|b| b.is_ascii_digit());
    let model = || {
        let (stem, kind) = name.rsplit_once('.')?;
        let (rest, total) = stem.rsplit_once("-of-")?;
        let (model, part) = rest.rsplit_once('-')?;
        (number(total) && number(part)).then(|| format!("{model}.{kind}"))
    };
    model().unwrap_or_else(|| name.to_owned())
}

/// Every regular file below `dir`, links not followed. What cannot be read is an error: a report must not miss a part.
fn files(dir: &Path, found: &mut Vec<(PathBuf, u64)>) -> Result<(), String> {
    let wrong = |e: std::io::Error| format!("{}: {e}", dir.display());
    for entry in fs::read_dir(dir).map_err(wrong)? {
        let entry = entry.map_err(wrong)?;
        let meta = entry.metadata().map_err(wrong)?;
        if meta.is_dir() {
            files(&entry.path(), found)?;
        } else if meta.is_file() {
            found.push((entry.path(), meta.len()));
        }
    }
    Ok(())
}

pub fn look(rule: &rules::Models) -> Result<Vec<Model>, String> {
    let mut found = Vec::new();
    files(&rule.root, &mut found)?;
    let mut models: BTreeMap<String, u64> = BTreeMap::new();
    for (path, bytes) in found {
        let inside = path.strip_prefix(&rule.root).unwrap_or(&path);
        *models.entry(whole(&inside.to_string_lossy())).or_default() += bytes;
    }
    let mut texts = Vec::new();
    for place in &rule.named_in {
        let mut found = Vec::new();
        if place.is_dir() {
            files(place, &mut found)?;
        } else {
            found.push((place.clone(), 0));
        }
        for (path, _) in found {
            let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            texts.push((
                path.display().to_string(),
                String::from_utf8_lossy(&bytes).into_owned(),
            ));
        }
    }
    let mut models: Vec<Model> = models
        .into_iter()
        .filter(|(_, bytes)| *bytes >= SMALLEST)
        .map(|(name, bytes)| {
            let file = name.rsplit('/').next().unwrap_or(&name);
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            Model {
                named_by: texts
                    .iter()
                    .filter(|(_, text)| text.contains(stem))
                    .map(|(path, _)| path.clone())
                    .collect(),
                successor: rule
                    .superseded
                    .iter()
                    .find(|(pattern, _)| matches(pattern, &name))
                    .map(|(_, by)| by.clone()),
                bytes,
                name,
            }
        })
        .collect();
    models.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::whole;

    #[test]
    fn the_parts_of_a_model_are_one() {
        assert_eq!(whole("m/x-Q4-00002-of-00005.gguf"), "m/x-Q4.gguf");
        assert_eq!(whole("m/x-Q4.gguf"), "m/x-Q4.gguf");
        assert_eq!(whole("m/x-1-of-2.gguf"), "m/x-1-of-2.gguf");
        assert_eq!(whole("m/readme"), "m/readme");
    }
}
