use crate::error::{DeltError, Result};
use serde::{Deserialize, Serialize};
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frontmatter {
  bump: BumpType,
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

/// Read package-owned changesets in filename order.
pub fn discover(directory: &Path) -> Result<Vec<Changeset>> {
  markdown_files(&directory.join(CHANGESETS_DIR))?
    .into_iter()
    .map(|path| {
      let invalid =
        |message: &str| DeltError::ReleaseFile(format!("{}: {message}", path.display()));
      let content = fs::read_to_string(&path).map_err(|error| invalid(&error.to_string()))?;
      let (yaml, body) =
        split_frontmatter(&content).ok_or_else(|| invalid("Expected YAML frontmatter."))?;
      let data: Frontmatter =
        serde_yaml::from_str(yaml).map_err(|error| invalid(&error.to_string()))?;
      if body.trim().is_empty() {
        return Err(invalid("Expected changelog text."));
      }
      Ok(Changeset {
        path,
        bump: data.bump,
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

pub fn render(bump: BumpType, body: &str) -> String {
  format!("---\nbump: {bump}\n---\n{body}")
}

pub fn create(directory: &Path, bump: BumpType, body: &str) -> Result<PathBuf> {
  let directory = directory.join(CHANGESETS_DIR);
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
        if let Err(error) = file.write_all(render(bump, &format!("\n{}\n", body.trim())).as_bytes())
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
