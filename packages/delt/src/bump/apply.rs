use super::plan::Plan;
use crate::changelog::{
  ChangelogEntry, generate_changelog_section, generate_global_changelog_section,
  group_changes_by_type, prepend_section,
};
use crate::changeset::{BumpType, discover, render};
use crate::config::{Project, json_bytes};
use crate::error::{DeltError, Result};
use crate::release::Manifest;
use crate::transaction::{Transaction, read_optional};
use crate::workspace::PackageJson;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Prepare the files and immutable manifest for one release target.
pub fn apply(project: &Project, plan: &Plan) -> Result<PathBuf> {
  let mut transaction = Transaction::default();
  let mut changelogs = Vec::new();
  for package in &plan.packages {
    let directory = project.package_dir(&package.name);
    let path = directory.join("package.json");
    let mut manifest = PackageJson::read(&path)?;
    if manifest.semver_version()? != package.old_version {
      return Err(DeltError::Bump(format!(
        "{} changed while preparing the release.",
        path.display()
      )));
    }
    manifest.set_version(&package.version);
    for update in plan
      .dependency_updates
      .iter()
      .filter(|update| update.package == package.name)
    {
      let range = manifest
        .dependencies_mut(update.kind)
        .and_then(|deps| deps.get_mut(&update.dependency))
        .filter(|range| **range == update.old_range)
        .ok_or_else(|| {
          DeltError::Bump(format!(
            "{}: {} changed while preparing the release.",
            path.display(),
            update.dependency
          ))
        })?;
      *range = update.new_range.clone();
    }
    transaction.write(path, json_bytes(&manifest)?);

    let cargo = directory.join("Cargo.toml");
    if project.config.sync_cargo_toml
      && let Some(data) = read_optional(&cargo)?
    {
      let data = String::from_utf8(data)
        .map_err(|error| DeltError::Bump(format!("{}: {error}", cargo.display())))?;
      let mut section = "";
      let mut lines = Vec::new();
      for line in data.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
          section = trimmed;
        }
        let key = trimmed.split_once('=').map(|(key, _)| key.trim());
        if section == "[package]" && key == Some("version") {
          lines.push(line.replacen(
            &format!("\"{}\"", package.old_version),
            &format!("\"{}\"", package.version),
            1,
          ));
        } else {
          lines.push(line.to_owned());
        }
      }
      let updated = lines.concat();
      if updated != data {
        transaction.write(cargo, updated);
      }
    }

    let summaries: Vec<_> = package
      .changesets
      .iter()
      .map(|changeset| (changeset.body.as_str(), changeset.bump))
      .collect();
    let mut changes = group_changes_by_type(&summaries);
    let reason = changes
      .entry(package.bump.unwrap_or(BumpType::Patch))
      .or_default();
    reason.extend(package.reasons.iter().cloned());
    if summaries.is_empty() && reason.is_empty() {
      let description = if package.bump.is_none() && package.version.pre.is_empty() {
        format!("Promote {} to stable.", package.old_version)
      } else if package.bump.is_none() {
        format!("Change the pre-release tag for {}.", package.name)
      } else {
        format!("Release with {}.", plan.target.name)
      };
      reason.push(description);
    }
    let entry = ChangelogEntry {
      package_name: package.name.clone(),
      version: package.version.to_string(),
      changes,
    };
    if project.workspace.is_solo()
      && (project.config.generate_packages_changelog || project.config.generate_global_changelog)
      || !project.workspace.is_solo() && project.config.generate_packages_changelog
    {
      let path = directory.join("CHANGELOG.md");
      let content = changelog(&path, &generate_changelog_section(&entry))?;
      transaction.write(path, content);
    }
    changelogs.push(entry);
  }
  if !project.workspace.is_solo() && project.config.generate_global_changelog {
    let path = project.root().join("CHANGELOG.md");
    let content = changelog(&path, &generate_global_changelog_section(&changelogs))?;
    transaction.write(path, content);
  }
  let manifest = Manifest::from_plan(project, plan)?;
  let path = manifest.path(project.root());
  if read_optional(&path)?.is_some() {
    return Err(DeltError::Bump(format!(
      "{} already exists.",
      path.display()
    )));
  }
  transaction.write(path.clone(), json_bytes(&manifest)?);
  let solo_package = project
    .workspace
    .is_solo()
    .then(|| project.packages.keys().next().map(String::as_str))
    .flatten();
  let current: HashMap<_, _> = discover(project.root(), solo_package)?
    .into_iter()
    .map(|file| (file.path.clone(), file))
    .collect();
  let consumed_packages: HashSet<&str> = plan
    .packages
    .iter()
    .map(|package| package.name.as_str())
    .collect();
  let mut touched_files = HashSet::new();
  for package in &plan.packages {
    for changeset in &package.changesets {
      let path = project.root().join(&changeset.path);
      let Some(file) = current.get(&path) else {
        return Err(DeltError::Bump(format!(
          "{} changed while preparing the release. Run the command again.",
          path.display()
        )));
      };
      // An editor may change a changeset while planning waits for npm.
      if file.entries.get(&package.name) != Some(&changeset.bump) || file.body != changeset.body {
        return Err(DeltError::Bump(format!(
          "{} changed while preparing the release. Run the command again.",
          path.display()
        )));
      }
      touched_files.insert(path);
    }
  }
  for path in touched_files {
    let file = &current[&path];
    let remaining: IndexMap<String, BumpType> = file
      .entries
      .iter()
      .filter(|(name, _)| !consumed_packages.contains(name.as_str()))
      .map(|(name, bump)| (name.clone(), *bump))
      .collect();
    if remaining.is_empty() {
      transaction.remove(path);
    } else {
      transaction.write(path, render(&remaining, &format!("\n{}\n", file.body)));
    }
  }
  transaction.commit()?;
  Ok(path)
}

fn changelog(path: &std::path::Path, section: &str) -> Result<String> {
  let content = String::from_utf8(read_optional(path)?.unwrap_or_default())
    .map_err(|error| DeltError::Changelog(format!("{}: {error}", path.display())))?;
  Ok(prepend_section(&content, section))
}
