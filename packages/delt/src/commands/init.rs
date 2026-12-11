use crate::config::{CONFIG_PATH, DeltConfig, Project, json_bytes, read_json};
use crate::error::{DeltError, Result};
use crate::transaction::{Transaction, lock, read_optional};
use crate::workspace::{find_workspace_root, load_workspace};
use inquire::{Confirm, Text};
use std::path::Path;

pub fn init(cwd: &Path, force: bool, non_interactive: bool) -> Result<()> {
  let root = find_workspace_root(cwd)?;
  let _lock = lock(&root)?;
  let path = root.join(CONFIG_PATH);
  if path.exists() {
    let existing: DeltConfig = read_json(&path)?;
    if existing.config_version != 2 {
      return Err(DeltError::Config(
        "Run `delt migrate` to upgrade this configuration.".into(),
      ));
    }
    if !force {
      println!("Delt is already initialized at {}.", path.display());
      return Ok(());
    }
  } else if ["delt.json", ".delt.json"]
    .iter()
    .any(|name| root.join(name).exists())
  {
    return Err(DeltError::Config(
      "Run `delt migrate` to upgrade this configuration.".into(),
    ));
  }
  let workspace = load_workspace(&root)?;
  let mut config = DeltConfig::default();
  if !non_interactive {
    config.base_branch = Text::new("Base branch:")
      .with_default(&config.base_branch)
      .prompt()
      .map_err(super::prompt_error)?;
    config.generate_packages_changelog = Confirm::new("Generate package changelogs?")
      .with_default(true)
      .prompt()
      .map_err(super::prompt_error)?;
    if !workspace.is_solo() {
      config.generate_global_changelog = Confirm::new("Generate a workspace changelog?")
        .with_default(false)
        .prompt()
        .map_err(super::prompt_error)?;
    }
  }
  let project = Project::from_config(workspace, config)?;
  let mut transaction = Transaction::default();
  transaction.write(path.clone(), json_bytes(&project.config)?);
  ignore_receipts(&root, &mut transaction)?;
  transaction.commit()?;
  println!("Created {}.", path.display());
  Ok(())
}

pub(crate) fn ignore_receipts(root: &Path, transaction: &mut Transaction) -> Result<()> {
  let path = root.join(".delt/.gitignore");
  let content = String::from_utf8(read_optional(&path)?.unwrap_or_default())
    .map_err(|error| DeltError::Config(format!("{}: {error}", path.display())))?;
  if !content.lines().any(|line| line == "/published/") {
    let prefix = if content.is_empty() {
      String::new()
    } else {
      format!("{}\n", content.trim_end_matches('\n'))
    };
    transaction.write(path, format!("{prefix}/published/\n"));
  }
  Ok(())
}
