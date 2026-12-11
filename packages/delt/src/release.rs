use crate::bump::{
  Plan, Requirement, check_requirements, dependency_name, matches_version, published_range,
};
use crate::changeset::{BumpType, CHANGESETS_DIR};
use crate::config::{Project, Target, read_json};
use crate::error::{DeltError, Result};
use crate::prerelease::series;
use crate::registry::{Registry, command_error, package_manager};
use crate::workspace::{DependencyKind, PackageJson};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Map each changeset left behind by an interrupted prepare to the packages its manifest released.
pub fn interrupted_entries<'a>(
  history: &'a [Manifest],
  project: &Project,
) -> HashMap<PathBuf, HashSet<&'a str>> {
  let mut consumed: HashMap<PathBuf, HashSet<&str>> = HashMap::new();
  for manifest in history {
    for path in manifest.leftover_changesets(project) {
      consumed.entry(path).or_default().extend(
        manifest
          .packages
          .iter()
          .map(|package| package.name.as_str()),
      );
    }
  }
  consumed
}

pub const MANIFEST_DIR: &str = ".delt/releases";
pub const RECEIPT_DIR: &str = ".delt/published";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
  pub manifest_version: u32,
  pub id: String,
  pub target: Target,
  pub base_commit: Option<String>,
  pub packages: Vec<ReleasePackage>,
  pub requirements: Vec<Requirement>,
  /// Changesets this release consumed, relative to the workspace root.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub changesets: Vec<RecordedChangeset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RecordedChangeset {
  Path(String),
  WithDigest { path: String, digest: String },
}

impl RecordedChangeset {
  fn path(&self) -> &str {
    match self {
      Self::Path(path) | Self::WithDigest { path, .. } => path,
    }
  }

  fn digest(&self) -> Option<&str> {
    match self {
      Self::Path(_) => None,
      Self::WithDigest { digest, .. } => Some(digest),
    }
  }
}

fn content_digest(bytes: &[u8]) -> String {
  let mut hash: u64 = 0xcbf29ce484222325;
  for &byte in bytes {
    hash ^= u64::from(byte);
    hash = hash.wrapping_mul(0x100000001b3);
  }
  format!("{hash:016x}")
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleasePackage {
  pub name: String,
  pub path: String,
  pub old_version: Version,
  pub version: Version,
  pub bump: Option<BumpType>,
  pub tag: String,
  pub private: bool,
  pub registry: Option<String>,
  pub access: String,
}

impl Manifest {
  pub fn from_plan(project: &Project, plan: &Plan) -> Result<Self> {
    let packages = plan
      .packages
      .iter()
      .map(|planned| {
        let package = &project.workspace.packages[&planned.name];
        let path = package
          .dir
          .strip_prefix(project.root())
          .expect("package within workspace");
        Ok(ReleasePackage {
          name: planned.name.clone(),
          path: portable_path(path),
          old_version: planned.old_version.clone(),
          version: planned.version.clone(),
          bump: planned.bump,
          tag: series(&planned.version)
            .map_or("latest", |(tag, _)| tag)
            .into(),
          private: package.package_json.private.unwrap_or(false),
          registry: package
            .package_json
            .publish_setting("registry")
            .map(str::to_owned),
          access: package
            .package_json
            .publish_setting("access")
            .unwrap_or(project.config.access.as_str())
            .into(),
        })
      })
      .collect::<Result<Vec<_>>>()?;
    let base_commit = Command::new("git")
      .args(["rev-parse", "--verify", "HEAD"])
      .current_dir(project.root())
      .output()
      .ok()
      .filter(|output| output.status.success())
      .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    let now = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_err(|error| DeltError::Other(error.to_string()))?;
    Ok(Self {
      manifest_version: 1,
      id: format!("{:032x}-{:08x}", now.as_nanos(), std::process::id()),
      target: plan.target.clone(),
      base_commit,
      packages,
      requirements: plan.requirements.clone(),
      changesets: plan
        .packages
        .iter()
        .flat_map(|package| &package.changesets)
        .map(|changeset| {
          let full_path = project.root().join(&changeset.path);
          let bytes = fs::read(&full_path)?;
          Ok(RecordedChangeset::WithDigest {
            path: portable_path(&changeset.path),
            digest: content_digest(&bytes),
          })
        })
        .collect::<Result<Vec<_>>>()?,
    })
  }

  /// Changesets of an installed manifest that an interrupted prepare left behind.
  pub fn leftover_changesets(&self, project: &Project) -> Vec<PathBuf> {
    if !self.matches_checkout(project) || self.receipt_path(project.root()).exists() {
      return Vec::new();
    }
    let changesets_dir = project.root().join(CHANGESETS_DIR);
    let Ok(canonical_root) = project.root().canonicalize() else {
      return Vec::new();
    };
    let Ok(canonical_dir) = changesets_dir.canonicalize() else {
      return Vec::new();
    };
    if !fs::symlink_metadata(&changesets_dir).is_ok_and(|meta| meta.is_dir())
      || !canonical_dir.starts_with(&canonical_root)
    {
      return Vec::new();
    }
    self
      .changesets
      .iter()
      .filter_map(|entry| {
        let rel = entry.path();
        if !Path::new(rel)
          .components()
          .all(|component| matches!(component, Component::Normal(_)))
        {
          return None;
        }
        let path = project.root().join(rel);
        let parent = path.parent()?;
        let in_allowed_dir = parent == changesets_dir
          && parent
            .canonicalize()
            .is_ok_and(|resolved| resolved.starts_with(&canonical_root));
        if !in_allowed_dir
          || path.extension().is_none_or(|ext| ext != "md")
          || path.file_name().is_none_or(|name| name == "README.md")
          || !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
        {
          return None;
        }
        if let Some(expected) = entry.digest() {
          let bytes = fs::read(&path).ok()?;
          if content_digest(&bytes) != expected {
            return None;
          }
        }
        Some(path)
      })
      .collect()
  }

  pub fn path(&self, root: &Path) -> PathBuf {
    root.join(MANIFEST_DIR).join(format!("{}.json", self.id))
  }

  pub fn receipt_path(&self, root: &Path) -> PathBuf {
    root.join(RECEIPT_DIR).join(&self.id)
  }

  pub fn read(path: &Path) -> Result<Self> {
    let manifest: Self = read_json(path)?;
    if manifest.manifest_version != 1
      || manifest.id.is_empty()
      || !manifest
        .id
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
      || path.file_stem().and_then(|name| name.to_str()) != Some(&manifest.id)
      || manifest.packages.is_empty()
    {
      return Err(DeltError::Bump(format!(
        "{}: Invalid release manifest.",
        path.display()
      )));
    }
    let mut names = HashSet::new();
    for package in &manifest.packages {
      if !names.insert(&package.name) || package.old_version == package.version {
        return Err(DeltError::Bump(format!(
          "{}: Invalid version change for {}.",
          path.display(),
          package.name
        )));
      }
    }
    Ok(manifest)
  }

  pub fn history(root: &Path) -> Result<Vec<Self>> {
    let entries = match fs::read_dir(root.join(MANIFEST_DIR)) {
      Ok(entries) => entries,
      Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
      Err(error) => return Err(error.into()),
    };
    let mut paths = Vec::new();
    for entry in entries {
      let entry = entry?;
      if entry.path().extension().is_some_and(|ext| ext == "json") {
        paths.push(entry.path());
      }
    }
    paths.sort();
    paths.iter().map(|path| Self::read(path)).collect()
  }

  pub fn matches_checkout(&self, project: &Project) -> bool {
    self.packages.iter().all(|item| {
      project
        .workspace
        .packages
        .get(&item.name)
        .is_some_and(|package| {
          package
            .package_json
            .semver_version()
            .is_ok_and(|version| version == item.version)
        })
    })
  }

  /// Check all package metadata before querying or mutating the registry.
  pub fn validate(&self, project: &Project) -> Result<()> {
    let target = project
      .groups
      .iter()
      .find(|group| group.target == self.target)
      .ok_or_else(|| DeltError::Bump(format!("Unknown release target {}.", self.target.name)))?;
    for item in &self.packages {
      let mismatch = |field: &str| {
        DeltError::Bump(format!(
          "Manifest {}: {} does not match the approved {field}.",
          self.id, item.name
        ))
      };
      if !target.members.contains(&item.name) {
        return Err(mismatch("target"));
      }
      let directory = project.package_dir(&item.name);
      let relative = directory
        .strip_prefix(project.root())
        .expect("package within workspace");
      if item.path != portable_path(relative)
        || !directory
          .canonicalize()?
          .starts_with(project.root().canonicalize()?)
      {
        return Err(mismatch("path"));
      }
      let path = directory.join("package.json");
      if !path.symlink_metadata()?.is_file() {
        return Err(mismatch("package.json path"));
      }
      let package = PackageJson::read(&path)?;
      if package.name.as_deref() != Some(&item.name) || package.semver_version()? != item.version {
        return Err(mismatch("name and version"));
      }
      if item.tag != series(&item.version).map_or("latest", |(tag, _)| tag)
        || !item.version.pre.is_empty() && series(&item.version).is_none()
      {
        return Err(mismatch("npm tag"));
      }
      if item.private != package.private.unwrap_or(false)
        || item.registry.as_deref() != package.publish_setting("registry")
        || item.access
          != package
            .publish_setting("access")
            .unwrap_or(project.config.access.as_str())
        || !matches!(item.access.as_str(), "public" | "restricted")
      {
        return Err(mismatch("publish settings"));
      }
    }
    for requirement in &self.requirements {
      if !self
        .packages
        .iter()
        .any(|package| package.name == requirement.package)
        || !project
          .workspace
          .packages
          .contains_key(&requirement.dependency)
      {
        return Err(DeltError::Bump(format!(
          "Manifest {}: Invalid dependency requirement.",
          self.id
        )));
      }
    }
    Ok(())
  }

  /// Check the ranges that the package manager will publish from this checkout.
  /// Packages already in the registry are skipped, so a retry is not blocked by them.
  pub fn blockers(&self, project: &Project, registry: &mut Registry) -> Result<Vec<String>> {
    let mut pending = Vec::new();
    for item in self.packages.iter().filter(|item| !item.private) {
      if !is_published(project, item, registry)? {
        pending.push(item);
      }
    }
    let mut requirements: Vec<Requirement> = Vec::new();
    // Live ranges replace recorded ones. A `workspace:*` range follows the current checkout.
    let mut checked = HashSet::new();
    let mut blockers = Vec::new();
    for item in &pending {
      let package = &project.workspace.packages[&item.name].package_json;
      for (kind, dependencies) in package.dependency_fields() {
        if kind == DependencyKind::Dev {
          continue;
        }
        for (key, spec) in dependencies {
          let Some(name) = dependency_name(project, &item.name, key, spec)? else {
            continue;
          };
          checked.insert((item.name.clone(), name.clone()));
          let dependency = &project.workspace.packages[&name].package_json;
          if dependency.private == Some(true) {
            blockers.push(format!("{} depends on private package {name}.", item.name));
            continue;
          }
          let version = dependency.semver_version()?;
          let range = published_range(spec, &version);
          if self.packages.iter().any(|package| package.name == name)
            && matches_version(&range, &version)
          {
            continue;
          }
          if !requirements.iter().any(|requirement| {
            requirement.package == item.name
              && requirement.dependency == name
              && requirement.range == range
          }) {
            requirements.push(Requirement {
              package: item.name.clone(),
              dependency: name,
              range,
              target: None,
            });
          }
        }
      }
    }
    for requirement in &self.requirements {
      if pending.iter().any(|item| item.name == requirement.package)
        && !checked.contains(&(requirement.package.clone(), requirement.dependency.clone()))
      {
        requirements.push(requirement.clone());
      }
    }
    blockers.extend(check_requirements(project, &requirements, registry));
    Ok(blockers)
  }
}

/// Publish missing versions in a manifest. A successful retry skips exact versions in npm.
pub fn publish(project: &Project, manifest: &Manifest, dry_run: bool) -> Result<()> {
  manifest.validate(project)?;
  let mut registry = Registry::default();
  let blockers = manifest.blockers(project, &mut registry)?;
  if !blockers.is_empty() && !dry_run {
    return Err(DeltError::Bump(blockers.join("\n")));
  }
  for blocker in blockers {
    println!("Blocked: {blocker}");
  }
  let packages = publish_order(project, manifest)?;
  for (index, item) in packages.iter().enumerate() {
    if item.private {
      println!("Skip {} (private)", item.name);
      continue;
    }
    println!("{}@{} ({})", item.name, item.version, item.tag);
    if dry_run {
      continue;
    }
    let mut operation = || -> Result<()> {
      if is_published(project, item, &mut registry)? {
        println!("  Version already exists.");
        return Ok(());
      }
      publish_package(project, item)
    };
    if let Err(error) = operation() {
      let remaining = packages[index..]
        .iter()
        .filter(|entry| !entry.private)
        .map(|entry| format!("{}@{}", entry.name, entry.version))
        .collect::<Vec<_>>()
        .join(", ");
      return Err(DeltError::Bump(format!(
        "{error}\nRetry manifest {}. Remaining versions: {remaining}",
        manifest.id
      )));
    }
  }
  if !dry_run && std::env::var("DELT_PUBLISH_RECEIPTS").as_deref() != Ok("0") {
    let receipt = manifest.receipt_path(project.root());
    fs::create_dir_all(receipt.parent().expect("receipt parent"))?;
    fs::write(receipt, [])?;
  }
  Ok(())
}

fn publish_order<'a>(project: &Project, manifest: &'a Manifest) -> Result<Vec<&'a ReleasePackage>> {
  let names: HashSet<_> = manifest
    .packages
    .iter()
    .map(|item| item.name.as_str())
    .collect();
  let mut dependencies = HashMap::new();
  for item in &manifest.packages {
    let mut internal = Vec::new();
    for (kind, field) in project.workspace.packages[&item.name]
      .package_json
      .dependency_fields()
    {
      if kind != DependencyKind::Dev {
        for (key, spec) in field {
          if let Some(name) = dependency_name(project, &item.name, key, spec)?
            && names.contains(name.as_str())
            && name != item.name
          {
            internal.push(name);
          }
        }
      }
    }
    dependencies.insert(&item.name, internal);
  }
  let mut remaining: Vec<_> = manifest.packages.iter().collect();
  let mut result = Vec::new();
  let mut ordered = HashSet::new();
  while !remaining.is_empty() {
    let index = remaining.iter().position(|item| {
      dependencies[&item.name]
        .iter()
        .all(|dependency| ordered.contains(dependency.as_str()))
    });
    let package = remaining.remove(index.unwrap_or(0));
    ordered.insert(package.name.as_str());
    result.push(package);
  }
  Ok(result)
}

fn is_published(project: &Project, item: &ReleasePackage, registry: &mut Registry) -> Result<bool> {
  registry.contains(
    project.package_dir(&item.name),
    &item.name,
    &item.version.to_string(),
    publish_registry(project, item)?.as_deref(),
  )
}

/// The package manager that publishes this package.
fn publish_manager(project: &Project, item: &ReleasePackage) -> Result<&'static str> {
  let package = &project.workspace.packages[&item.name].package_json;
  let workspace_specs = package
    .dependency_fields()
    .any(|(_, field)| field.values().any(|spec| spec.starts_with("workspace:")));
  if !workspace_specs {
    return Ok("npm");
  }
  let manager = project
    .workspace
    .root_package_json
    .extra
    .get("packageManager")
    .and_then(serde_json::Value::as_str)
    .and_then(|manager| manager.split_once('@'))
    .map(|(manager, _)| manager);
  match manager {
    Some("pnpm") => Ok("pnpm"),
    Some("bun") => Ok("bun"),
    Some("yarn") => Ok("yarn"),
    _ if project.root().join("pnpm-workspace.yaml").exists() => Ok("pnpm"),
    _ => Err(DeltError::Bump(format!(
      "{} uses workspace dependencies. Configure pnpm, Bun, or Yarn as its package manager.",
      item.name
    ))),
  }
}

/// The registry that receives the package. Yarn reads its own config instead of npm's.
fn publish_registry(project: &Project, item: &ReleasePackage) -> Result<Option<String>> {
  if item.registry.is_some() || publish_manager(project, item)? != "yarn" {
    return Ok(item.registry.clone());
  }
  for key in ["npmPublishRegistry", "npmRegistryServer"] {
    let output = package_manager("yarn")
      .current_dir(project.package_dir(&item.name))
      .args(["config", "get", key])
      .output()?;
    if !output.status.success() {
      return Err(command_error(
        &format!("Could not read the Yarn {key} setting"),
        &output,
      ));
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !value.is_empty()
      && value != "undefined"
      && value != "null"
      && (value.starts_with("http://") || value.starts_with("https://"))
    {
      return Ok(Some(value));
    }
  }
  Err(DeltError::Bump(format!(
    "Could not resolve the Yarn publish registry for {}.",
    item.name
  )))
}

fn publish_package(project: &Project, item: &ReleasePackage) -> Result<()> {
  let directory = project.package_dir(&item.name);
  let mut command = match publish_manager(project, item)? {
    "pnpm" => pnpm_publish(),
    "yarn" => {
      let mut command = package_manager("yarn");
      command.arg("npm");
      command
    }
    manager => package_manager(manager),
  };
  command
    .current_dir(directory)
    .args(["publish", "--tag", &item.tag, "--access", &item.access]);
  if let Some(registry) = &item.registry {
    command.env("npm_config_registry", registry);
  }
  let output = command.output()?;
  if !output.status.success() {
    return Err(command_error(
      &format!("Could not publish {}@{}", item.name, item.version),
      &output,
    ));
  }
  println!("  Published.");
  Ok(())
}

fn pnpm_publish() -> Command {
  let mut command = package_manager("pnpm");
  command.env("npm_config_git_checks", "false");
  command
}

fn portable_path(path: &Path) -> String {
  if path.as_os_str().is_empty() {
    ".".into()
  } else {
    path
      .iter()
      .map(|component| component.to_string_lossy())
      .collect::<Vec<_>>()
      .join("/")
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::config::TargetKind;
  use tempfile::tempdir;

  #[test]
  fn leftover_changesets_ignores_unsafe_paths_and_recreated_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".delt/changesets")).unwrap();
    fs::write(
      root.join("package.json"),
      r#"{"name":"solo","version":"1.0.1"}"#,
    )
    .unwrap();
    fs::write(root.join(".delt/config.json"), r#"{"configVersion":2}"#).unwrap();
    fs::write(root.join("victim.txt"), "keep").unwrap();
    let original = b"---\nbump: patch\n---\n\nFix bug\n";
    let recreated = b"---\nbump: minor\n---\n\nFix bug\n";
    fs::write(root.join(".delt/changesets/fix-bug.md"), recreated).unwrap();
    fs::write(root.join(".delt/changesets/same.md"), original).unwrap();

    let project = Project::load(root).unwrap();
    let manifest = Manifest {
      manifest_version: 1,
      id: "00000000000000000000000000000001-00000001".into(),
      target: Target {
        kind: TargetKind::Package,
        name: "solo".into(),
      },
      base_commit: None,
      packages: vec![ReleasePackage {
        name: "solo".into(),
        path: ".".into(),
        old_version: Version::parse("1.0.0").unwrap(),
        version: Version::parse("1.0.1").unwrap(),
        bump: Some(BumpType::Patch),
        tag: "latest".into(),
        private: false,
        registry: None,
        access: "public".into(),
      }],
      requirements: Vec::new(),
      changesets: vec![
        RecordedChangeset::Path("../victim.txt".into()),
        RecordedChangeset::Path("victim.txt".into()),
        RecordedChangeset::WithDigest {
          path: ".delt/changesets/fix-bug.md".into(),
          digest: content_digest(original),
        },
        RecordedChangeset::WithDigest {
          path: ".delt/changesets/same.md".into(),
          digest: content_digest(original),
        },
      ],
    };

    let leftovers = manifest.leftover_changesets(&project);
    assert_eq!(leftovers, vec![root.join(".delt/changesets/same.md")]);
  }

  #[cfg(unix)]
  #[test]
  fn leftover_changesets_ignores_symlinked_changesets_dir() {
    use std::os::unix::fs::symlink;

    let outside = tempdir().unwrap();
    fs::write(outside.path().join("external.md"), "keep").unwrap();

    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".delt")).unwrap();
    fs::write(
      root.join("package.json"),
      r#"{"name":"solo","version":"1.0.1"}"#,
    )
    .unwrap();
    fs::write(root.join(".delt/config.json"), r#"{"configVersion":2}"#).unwrap();
    symlink(outside.path(), root.join(".delt/changesets")).unwrap();

    let project = Project::load(root).unwrap();
    let manifest = Manifest {
      manifest_version: 1,
      id: "00000000000000000000000000000001-00000002".into(),
      target: Target {
        kind: TargetKind::Package,
        name: "solo".into(),
      },
      base_commit: None,
      packages: vec![ReleasePackage {
        name: "solo".into(),
        path: ".".into(),
        old_version: Version::parse("1.0.0").unwrap(),
        version: Version::parse("1.0.1").unwrap(),
        bump: Some(BumpType::Patch),
        tag: "latest".into(),
        private: false,
        registry: None,
        access: "public".into(),
      }],
      requirements: Vec::new(),
      changesets: vec![RecordedChangeset::Path(
        ".delt/changesets/external.md".into(),
      )],
    };

    assert!(manifest.leftover_changesets(&project).is_empty());
  }
}
