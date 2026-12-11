use crate::config::{PackageConfig, Project, json_bytes, resolve_patterns, validate_tag};
use crate::error::{DeltError, Result};
use crate::transaction::{Transaction, lock};
use crate::workspace::find_workspace_root;
use inquire::MultiSelect;
use std::collections::BTreeSet;
use std::path::Path;

pub fn pre(cwd: &Path, packages: &[String], tag: Option<String>) -> Result<()> {
  if let Some(tag) = &tag {
    validate_tag(tag)?;
  }
  let _lock = lock(&find_workspace_root(cwd)?)?;
  let project = Project::load(cwd)?;
  let names = if !packages.is_empty() {
    resolve_patterns(packages, project.packages.keys().map(String::as_str))?
  } else if let Some(name) = project.current_package(cwd) {
    vec![name.into()]
  } else {
    MultiSelect::new(
      "Select packages:",
      project.packages.keys().cloned().collect(),
    )
    .prompt()
    .map_err(super::prompt_error)?
  };
  let mut names: BTreeSet<_> = names.into_iter().collect();
  if names.is_empty() {
    return Err(DeltError::Cli("Select at least one package.".into()));
  }
  for group in project.groups.iter().filter(|group| group.fixed) {
    if group.members.iter().any(|name| names.contains(name)) {
      names.extend(group.members.iter().cloned());
    }
  }
  let mut transaction = Transaction::default();
  for name in &names {
    let path = project.settings_path(name);
    if project.packages[name].pre_release == tag {
      continue;
    }
    let settings = PackageConfig {
      pre_release: tag.clone(),
    };
    if project.workspace.is_solo() {
      let mut config = project.config.clone();
      config.package = if tag.is_some() { Some(settings) } else { None };
      transaction.write(path, json_bytes(&config)?);
    } else if tag.is_some() {
      transaction.write(path, json_bytes(&settings)?);
    } else {
      transaction.remove(path);
    }
  }
  transaction.commit()?;
  for name in names {
    println!("{name}: {}", tag.as_deref().unwrap_or("stable"));
  }
  Ok(())
}

pub fn pre_status(cwd: &Path) -> Result<()> {
  let project = Project::load(cwd)?;
  for (name, settings) in &project.packages {
    let version = project.workspace.packages[name]
      .package_json
      .semver_version()?;
    println!(
      "{name} ({version}): {}",
      settings.pre_release.as_deref().unwrap_or("stable")
    );
  }
  Ok(())
}
