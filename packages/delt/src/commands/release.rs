use crate::bump::{apply, plan};
use crate::changeset::{discover, render};
use crate::config::{Project, Target, TargetKind};
use crate::error::{DeltError, Result};
use crate::registry::Registry;
use crate::release::{Manifest, interrupted_entries, publish};
use crate::transaction::{Transaction, lock};
use crate::workspace::find_workspace_root;
use inquire::Select;
use serde_json::json;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

pub fn check(cwd: &Path, machine: bool, manifest: Option<&Path>) -> Result<()> {
  let project = Project::load(cwd)?;
  let mut registry = Registry::default();
  if let Some(path) = manifest {
    let path = resolve_manifest(cwd, &project, path);
    let manifest = Manifest::read(&path)?;
    manifest.validate(&project)?;
    let blockers = manifest.blockers(&project, &mut registry)?;
    if machine {
      println!("{}", json!({ "manifest": manifest, "blockers": blockers }));
    } else if blockers.is_empty() {
      println!("Manifest {} is ready to publish.", manifest.id);
    } else {
      println!("{}", blockers.join("\n"));
    }
    return Ok(());
  }
  let history = Manifest::history(project.root())?;
  let plans = plan(&project, &history, &mut registry)?;
  let prepared: Vec<_> = history.iter().filter(|manifest| {
    manifest.matches_checkout(&project) && !manifest.receipt_path(project.root()).exists()
  }).map(|manifest| {
    json!({ "path": relative_path(&project, &manifest.path(project.root())), "manifest": manifest })
  }).collect();
  if machine {
    println!(
      "{}",
      json!({ "baseBranch": project.config.base_branch, "targets": plans, "manifests": prepared })
    );
  } else {
    if plans.is_empty() {
      println!("No pending release targets.");
    }
    for plan in plans {
      plan.print();
    }
    for manifest in prepared {
      println!(
        "Prepared manifest: {}",
        manifest["path"].as_str().unwrap_or_default()
      );
    }
  }
  Ok(())
}

pub fn bump(
  cwd: &Path,
  package: Option<String>,
  group: Option<String>,
  dry_run: bool,
) -> Result<()> {
  let _lock = (!dry_run)
    .then(|| lock(&find_workspace_root(cwd)?))
    .transpose()?;
  let project = Project::load(cwd)?;
  let history = Manifest::history(project.root())?;
  if !dry_run {
    finish_interrupted(&history, &project)?;
  }
  let plans = plan(&project, &history, &mut Registry::default())?;
  if let Some(name) = &package
    && let Some(group) = project
      .groups
      .iter()
      .find(|group| group.target.kind == TargetKind::Group && group.members.contains(name))
  {
    return Err(DeltError::Cli(format!(
      "{name} belongs to {}. Use `delt bump --group {}`.",
      group.target.name, group.target.name
    )));
  }
  let selected = package
    .map(|name| Target {
      kind: TargetKind::Package,
      name,
    })
    .or_else(|| {
      group.map(|name| Target {
        kind: TargetKind::Group,
        name,
      })
    });
  let plan = if let Some(selected) = selected {
    plans
      .iter()
      .find(|plan| plan.target == selected)
      .ok_or_else(|| DeltError::Bump(format!("No pending release for {}.", selected.name)))?
  } else {
    match plans.as_slice() {
      [] => return Err(DeltError::Bump("No pending release targets.".into())),
      [plan] => plan,
      _ if std::io::stdin().is_terminal() => {
        let choices = plans
          .iter()
          .map(|plan| format!("{} {}", plan.target.selector(), plan.target.name))
          .collect();
        let selected = Select::new("Which release should Delt prepare?", choices)
          .raw_prompt()
          .map_err(super::prompt_error)?;
        &plans[selected.index]
      }
      _ => {
        return Err(DeltError::Cli(
          "Several releases are pending. Pass --package or --group.".into(),
        ));
      }
    }
  };
  plan.print();
  if !dry_run {
    let path = apply(&project, plan)?;
    println!("Manifest: {}", relative_path(&project, &path).display());
  }
  Ok(())
}

pub fn release(cwd: &Path, path: Option<&Path>, dry_run: bool) -> Result<()> {
  let _lock = (!dry_run)
    .then(|| lock(&find_workspace_root(cwd)?))
    .transpose()?;
  let project = Project::load(cwd)?;
  let manifest = if let Some(path) = path {
    Manifest::read(&resolve_manifest(cwd, &project, path))?
  } else {
    let mut manifests: Vec<_> = Manifest::history(project.root())?
      .into_iter()
      .filter(|manifest| {
        manifest.matches_checkout(&project) && !manifest.receipt_path(project.root()).exists()
      })
      .collect();
    match manifests.len() {
      0 => {
        return Err(DeltError::Bump(
          "No prepared manifests. Run `delt bump` first.".into(),
        ));
      }
      1 => manifests.remove(0),
      _ => {
        return Err(DeltError::Bump(
          "Several releases are prepared. Pass --manifest.".into(),
        ));
      }
    }
  };
  publish(&project, &manifest, dry_run)
}

/// Remove changesets that an interrupted `delt bump` installed a manifest for but did not delete.
fn finish_interrupted(history: &[Manifest], project: &Project) -> Result<()> {
  let consumed = interrupted_entries(history, project);
  if consumed.is_empty() {
    return Ok(());
  }
  let mut transaction = Transaction::default();
  for file in discover(project.root(), project.solo_package())? {
    let Some(packages) = consumed.get(&file.path) else {
      continue;
    };
    println!(
      "Cleaning {} after an interrupted prepare.",
      relative_path(project, &file.path).display()
    );
    let remaining = file.without(packages);
    if remaining.is_empty() {
      transaction.remove(file.path);
    } else {
      transaction.write(file.path, render(&remaining, &format!("\n{}\n", file.body)));
    }
  }
  transaction.commit()
}

fn resolve_manifest(cwd: &Path, project: &Project, path: &Path) -> PathBuf {
  if path.is_absolute() || cwd.join(path).exists() {
    cwd.join(path)
  } else {
    project.root().join(path)
  }
}

fn relative_path<'a>(project: &Project, path: &'a Path) -> &'a Path {
  path
    .strip_prefix(project.root())
    .expect("manifest inside workspace")
}
