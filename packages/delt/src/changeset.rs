use crate::error::{DeltError, Result};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const CHANGESETS_DIR: &str = ".delt/changesets";

/// The semantic version change requested by a changeset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BumpType {
  Patch,
  Minor,
  Major,
}

impl std::fmt::Display for BumpType {
  fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
    formatter.write_str(match self {
      Self::Patch => "patch",
      Self::Minor => "minor",
      Self::Major => "major",
    })
  }
}

impl std::str::FromStr for BumpType {
  type Err = DeltError;

  fn from_str(value: &str) -> Result<Self> {
    match value {
      "patch" => Ok(Self::Patch),
      "minor" => Ok(Self::Minor),
      "major" => Ok(Self::Major),
      _ => Err(DeltError::ReleaseFile(format!(
        "Invalid bump {value:?}. Use patch, minor, or major."
      ))),
    }
  }
}

#[derive(Debug, Clone, Serialize)]
pub struct Changeset {
  pub path: PathBuf,
  pub bump: BumpType,
  #[serde(skip)]
  pub body: String,
}

#[derive(Debug, Clone)]
pub struct ChangesetFile {
  pub path: PathBuf,
  pub entries: IndexMap<String, BumpType>,
  pub body: String,
}

impl ChangesetFile {
  /// Entries left after the given packages consume theirs.
  pub fn without(&self, packages: &HashSet<&str>) -> IndexMap<String, BumpType> {
    self
      .entries
      .iter()
      .filter(|(name, _)| !packages.contains(name.as_str()))
      .map(|(name, bump)| (name.clone(), *bump))
      .collect()
  }
}

/// Read frontmatter entries. `bump: <type>` is solo shorthand only in a single-package repository,
/// so a monorepo package named "bump" stays readable.
fn parse_entries(
  yaml: &str,
  solo_package: Option<&str>,
) -> serde_yaml::Result<IndexMap<String, BumpType>> {
  let entries: IndexMap<String, BumpType> = serde_yaml::from_str(yaml)?;
  match (solo_package, entries.get("bump")) {
    (Some(name), Some(bump)) if entries.len() == 1 => {
      Ok(IndexMap::from([(name.to_owned(), *bump)]))
    }
    _ => Ok(entries),
  }
}

pub fn split_frontmatter(content: &str) -> Option<(&str, &str)> {
  let (opening, rest) = content.split_once('\n')?;
  if opening.trim_end() != "---" {
    return None;
  }
  let mut offset = 0;
  for line in rest.split_inclusive('\n') {
    if line.trim_end() == "---" {
      return Some((&rest[..offset], &rest[offset + line.len()..]));
    }
    offset += line.len();
  }
  None
}

/// Read root-level changesets in filename order.
pub fn discover(root: &Path, solo_package: Option<&str>) -> Result<Vec<ChangesetFile>> {
  markdown_files(&root.join(CHANGESETS_DIR))?
    .into_iter()
    .map(|path| {
      let invalid =
        |message: &str| DeltError::ReleaseFile(format!("{}: {message}", path.display()));
      let content = fs::read_to_string(&path).map_err(|error| invalid(&error.to_string()))?;
      let (yaml, body) =
        split_frontmatter(&content).ok_or_else(|| invalid("Expected YAML frontmatter."))?;
      let entries =
        parse_entries(yaml, solo_package).map_err(|error| invalid(&error.to_string()))?;
      if entries.is_empty() {
        return Err(invalid("Expected at least one package bump."));
      }
      if body.trim().is_empty() {
        return Err(invalid("Expected changelog text."));
      }
      Ok(ChangesetFile {
        path,
        entries,
        body: body.trim().into(),
      })
    })
    .collect()
}

pub fn markdown_files(directory: &Path) -> Result<Vec<PathBuf>> {
  let entries = match fs::read_dir(directory) {
    Ok(entries) => entries,
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
    Err(error) => {
      return Err(DeltError::ReleaseFile(format!(
        "{}: {error}",
        directory.display()
      )));
    }
  };
  let mut files = Vec::new();
  for entry in entries {
    let entry = entry?;
    let path = entry.path();
    if path.extension().is_some_and(|extension| extension == "md")
      && path.file_name().is_some_and(|name| name != "README.md")
    {
      if !entry.file_type()?.is_file() {
        return Err(DeltError::ReleaseFile(format!(
          "{}: Expected a regular file.",
          path.display()
        )));
      }
      files.push(path);
    }
  }
  files.sort();
  Ok(files)
}

pub fn render(entries: &IndexMap<String, BumpType>, body: &str) -> String {
  let mut frontmatter = String::from("---\n");
  for (name, bump) in entries {
    frontmatter.push_str(&format!("{name:?}: {bump}\n"));
  }
  frontmatter.push_str("---\n");
  frontmatter.push_str(body);
  frontmatter
}

pub fn create(root: &Path, entries: &IndexMap<String, BumpType>, body: &str) -> Result<PathBuf> {
  let directory = root.join(CHANGESETS_DIR);
  fs::create_dir_all(&directory)?;
  let mut slug = body
    .trim()
    .lines()
    .next()
    .unwrap_or_default()
    .split(|c: char| !c.is_ascii_alphanumeric())
    .filter(|word| !word.is_empty())
    .take(6)
    .collect::<Vec<_>>()
    .join("-")
    .to_ascii_lowercase();
  slug.truncate(60);
  if slug.is_empty() || slug == "readme" {
    slug = "change".into();
  }
  for suffix in 1.. {
    let filename = if suffix == 1 {
      format!("{slug}.md")
    } else {
      format!("{slug}-{suffix}.md")
    };
    let path = directory.join(filename);
    match OpenOptions::new().write(true).create_new(true).open(&path) {
      Ok(mut file) => {
        if let Err(error) =
          file.write_all(render(entries, &format!("\n{}\n", body.trim())).as_bytes())
        {
          let _ = fs::remove_file(&path);
          return Err(error.into());
        }
        return Ok(path);
      }
      Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
      Err(error) => return Err(error.into()),
    }
  }
  unreachable!()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_solo_shorthand() {
    let entries = parse_entries(
      "bump: patch
",
      Some("solo"),
    )
    .unwrap();
    assert_eq!(entries, IndexMap::from([("solo".into(), BumpType::Patch)]));
  }

  #[test]
  fn reads_package_named_bump_in_monorepo() {
    let entries = parse_entries(
      "\"bump\": patch
",
      None,
    )
    .unwrap();
    assert_eq!(entries, IndexMap::from([("bump".into(), BumpType::Patch)]));
  }

  #[test]
  fn reads_package_entries() {
    let entries = parse_entries(
      "\"a\": patch
bump: major
",
      None,
    )
    .unwrap();
    assert_eq!(entries.len(), 2);
  }
}
