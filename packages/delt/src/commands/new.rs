use crate::changeset::{BumpType, create};
use crate::config::Project;
use crate::error::{DeltError, Result};
use crate::transaction::lock;
use crate::workspace::find_workspace_root;
use indexmap::IndexMap;
use inquire::{MultiSelect, Select, Text};
use std::path::Path;

pub fn new(
  cwd: &Path,
  default_bump: Option<BumpType>,
  packages: &[String],
  summary: Option<String>,
  details: Option<String>,
) -> Result<()> {
  let _lock = lock(&find_workspace_root(cwd)?)?;
  let project = Project::load(cwd)?;
  let selected = if !packages.is_empty() {
    packages.to_vec()
  } else if let Some(name) = project.current_package(cwd) {
    vec![name.to_owned()]
  } else {
    MultiSelect::new(
      "Which packages changed?",
      project.packages.keys().cloned().collect(),
    )
    .prompt()
    .map_err(super::prompt_error)?
  };
  if selected.is_empty() {
    return Err(DeltError::Cli("Select at least one package.".into()));
  }
  let mut changes = IndexMap::new();
  for selected in selected {
    let (name, bump) = selected
      .split_once(':')
      .map_or((selected.as_str(), None), |(name, bump)| (name, Some(bump)));
    if !project.packages.contains_key(name) {
      return Err(DeltError::Cli(format!("Unknown managed package {name:?}.")));
    }
    let bump = match (bump, default_bump) {
      (Some(bump), _) => bump.parse()?,
      (None, Some(bump)) => bump,
      (None, None) => Select::new(
        &format!("Bump for {name}:"),
        vec![BumpType::Patch, BumpType::Minor, BumpType::Major],
      )
      .prompt()
      .map_err(super::prompt_error)?,
    };
    if changes.insert(name.to_owned(), bump).is_some() {
      return Err(DeltError::Cli(format!(
        "Package {name} was selected more than once."
      )));
    }
  }
  let summary = match summary {
    Some(summary) => summary,
    None => Text::new("Summary of the change:")
      .prompt()
      .map_err(super::prompt_error)?,
  };
  if summary.trim().is_empty() {
    return Err(DeltError::Cli("Enter a summary for the changeset.".into()));
  }
  let body = match details {
    Some(details) if !details.trim().is_empty() => {
      format!("{}\n\n{}", summary.trim(), details.trim())
    }
    _ => summary,
  };
  let mut created = Vec::new();
  for (name, bump) in changes {
    match create(project.package_dir(&name), bump, &body) {
      Ok(path) => created.push(path),
      Err(error) => {
        for path in created {
          std::fs::remove_file(path)?;
        }
        return Err(error);
      }
    }
  }
  for path in created {
    println!("Created {}.", path.display());
  }
  Ok(())
}
