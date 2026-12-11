use crate::changeset::{BumpType, markdown_files, render, split_frontmatter};
use crate::commands::ignore_receipts;
use crate::config::{
  Access, CONFIG_PATH, DeltConfig, InternalDepUpdate, PACKAGE_CONFIG_PATH, PackageConfig, Project,
  config_error, json_bytes, read_json, resolve_patterns, validate_tag,
};
use crate::error::{DeltError, Result};
use crate::prerelease::series;
use crate::transaction::{Transaction, lock, read_optional};
use crate::workspace::{find_workspace_root, load_workspace};
use indexmap::IndexMap;
use serde::Deserialize;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LegacyConfig {
  release_dir: String,
  base_branch: String,
  fixed: Vec<Vec<String>>,
  linked: Vec<Vec<String>>,
  pre_mode: Vec<LegacyPreMode>,
  changelog: bool,
  generate_packages_changelog: bool,
  generate_global_changelog: bool,
  update_internal_dependencies: InternalDepUpdate,
  sync_cargo_toml: bool,
  access: Access,
}

impl Default for LegacyConfig {
  fn default() -> Self {
    Self {
      release_dir: ".delt".into(),
      base_branch: "main".into(),
      fixed: Vec::new(),
      linked: Vec::new(),
      pre_mode: Vec::new(),
      changelog: true,
      generate_packages_changelog: true,
      generate_global_changelog: false,
      update_internal_dependencies: InternalDepUpdate::Patch,
      sync_cargo_toml: false,
      access: Access::Public,
    }
  }
}

#[derive(Deserialize)]
struct LegacyPreMode {
  tag: String,
  packages: Vec<String>,
}

#[derive(Deserialize)]
struct LegacyPreState {
  pre_versions: IndexMap<String, LegacyCounter>,
}

#[derive(Deserialize)]
struct LegacyCounter {
  tag: String,
  count: u64,
}

pub fn migrate(cwd: &Path, dry_run: bool) -> Result<()> {
  let root = find_workspace_root(cwd)?;
  let _lock = (!dry_run).then(|| lock(&root)).transpose()?;
  let path = [CONFIG_PATH, "delt.json", ".delt.json"]
    .into_iter()
    .map(|name| root.join(name))
    .find(|path| path.exists())
    .ok_or_else(|| DeltError::Config("No legacy configuration found.".into()))?;
  let raw: serde_json::Value = read_json(&path)?;
  if let Some(version) = raw.get("configVersion") {
    if version.as_u64() == Some(2) {
      println!("Delt v2 configuration already exists.");
      return Ok(());
    }
    if version.as_u64() != Some(1) {
      return Err(config_error(&path, "Unsupported configVersion."));
    }
  }
  let legacy: LegacyConfig =
    serde_json::from_value(raw).map_err(|error| config_error(&path, error))?;
  let parent = path.parent().expect("config parent");
  let candidate = Path::new(&legacy.release_dir);
  let release_dir = if parent.file_name() == Some(candidate.as_os_str()) {
    parent.to_owned()
  } else {
    parent.join(candidate)
  };
  let prepared = release_dir.join("releaseplan.txt");
  if prepared.exists() {
    return Err(config_error(
      &prepared,
      "Publish or discard this prepared release with Delt v1 before migrating.",
    ));
  }
  if release_dir.exists()
    && !release_dir
      .canonicalize()?
      .starts_with(root.canonicalize()?)
  {
    return Err(config_error(
      &release_dir,
      "Move the legacy release directory inside the workspace before migrating.",
    ));
  }
  let workspace = load_workspace(&root)?;
  let mut config = DeltConfig {
    base_branch: legacy.base_branch,
    fixed: name_groups("fixed", legacy.fixed),
    linked: name_groups("linked", legacy.linked),
    generate_packages_changelog: legacy.changelog
      && (workspace.is_solo() || legacy.generate_packages_changelog),
    generate_global_changelog: legacy.changelog && legacy.generate_global_changelog,
    update_internal_dependencies: legacy.update_internal_dependencies,
    sync_cargo_toml: legacy.sync_cargo_toml,
    access: legacy.access,
    ..DeltConfig::default()
  };
  let mut tags = IndexMap::new();
  for mode in legacy.pre_mode {
    validate_tag(&mode.tag)?;
    for name in resolve_patterns(
      &mode.packages,
      workspace.packages.keys().map(String::as_str),
    )? {
      tags.entry(name).or_insert_with(|| mode.tag.clone());
    }
  }
  let pre_path = release_dir.join("pre.json");
  if pre_path.exists() {
    let state: LegacyPreState = read_json(&pre_path)?;
    for (name, counter) in state.pre_versions {
      let package = workspace
        .packages
        .get(&name)
        .ok_or_else(|| config_error(&pre_path, format!("Unknown package {name}.")))?;
      if counter.count != 0
        && series(&package.package_json.semver_version()?) != Some((&counter.tag, counter.count))
      {
        return Err(config_error(
          &pre_path,
          format!(
            "The recorded pre-release counter for {name} differs from its checked-in version."
          ),
        ));
      }
    }
  }
  for (name, tag) in &tags {
    let version = workspace.packages[name].package_json.semver_version()?;
    if !version.pre.is_empty() && series(&version).is_none() {
      return Err(config_error(
        &path,
        format!("Cannot preserve the pre-release counter for {name} at {version}."),
      ));
    }
    if workspace.is_solo() {
      config.package = Some(PackageConfig {
        pre_release: Some(tag.clone()),
      });
    }
  }
  let project = Project::from_config(workspace, config)?;
  // Existing package configs survive migration, so compare the tags the planner will see.
  let effective_tag = |name: &String| {
    tags.get(name).or_else(|| {
      project
        .packages
        .get(name)
        .and_then(|settings| settings.pre_release.as_ref())
    })
  };
  for group in project.groups.iter().filter(|group| group.fixed) {
    if group
      .members
      .iter()
      .any(|name| effective_tag(name) != effective_tag(&group.members[0]))
    {
      return Err(config_error(
        &path,
        format!(
          "Fixed group {} has inconsistent pre-release tags.",
          group.target.name
        ),
      ));
    }
  }
  let mut transaction = Transaction::default();
  for (name, tag) in tags {
    if !project.workspace.is_solo() {
      let destination = project.package_dir(&name).join(PACKAGE_CONFIG_PATH);
      write_new(
        &mut transaction,
        destination,
        json_bytes(&PackageConfig {
          pre_release: Some(tag),
        })?,
      )?;
    }
  }
  for file in markdown_files(&release_dir)? {
    let content = fs::read_to_string(&file)?;
    let (frontmatter, body) = split_frontmatter(&content)
      .ok_or_else(|| config_error(&file, "Expected legacy changeset frontmatter."))?;
    let entries: IndexMap<String, BumpType> =
      serde_yaml::from_str(frontmatter).map_err(|error| config_error(&file, error))?;
    if entries.is_empty() || body.trim().is_empty() {
      return Err(config_error(
        &file,
        "Expected package bumps and changelog text.",
      ));
    }
    for name in entries.keys() {
      if !project.packages.contains_key(name) {
        return Err(config_error(&file, format!("Unknown package {name}.")));
      }
    }
    let destination = root
      .join(crate::changeset::CHANGESETS_DIR)
      .join(file.file_name().expect("changeset filename"));
    if destination != file {
      write_new(&mut transaction, destination, render(&entries, body))?;
      transaction.remove(file);
    }
  }
  let new_path = root.join(CONFIG_PATH);
  if path != new_path {
    transaction.remove(path);
  }
  transaction.write(new_path, json_bytes(&project.config)?);
  transaction.remove(pre_path);
  ignore_receipts(&root, &mut transaction)?;
  if dry_run {
    println!("Migration preview");
    for path in transaction.paths() {
      println!("  {}", path.strip_prefix(&root).unwrap_or(path).display());
    }
  } else {
    transaction.commit()?;
    println!("Migrated to Delt v2.");
  }
  Ok(())
}

fn name_groups(prefix: &str, groups: Vec<Vec<String>>) -> IndexMap<String, Vec<String>> {
  groups
    .into_iter()
    .enumerate()
    .map(|(index, members)| (format!("{prefix}-{}", index + 1), members))
    .collect()
}

fn write_new(
  transaction: &mut Transaction,
  path: std::path::PathBuf,
  content: impl Into<Vec<u8>>,
) -> Result<()> {
  if read_optional(&path)?.is_some() {
    return Err(config_error(
      &path,
      "Migration would overwrite an existing file.",
    ));
  }
  transaction.write(path, content);
  Ok(())
}
