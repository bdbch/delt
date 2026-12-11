use crate::error::{DeltError, Result};
use crate::workspace::{Workspace, find_workspace_root, load_workspace};
use glob::{MatchOptions, Pattern};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const CONFIG_PATH: &str = ".delt/config.json";
pub const PACKAGE_CONFIG_PATH: &str = ".delt/package-config.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InternalDepUpdate {
  Always,
  #[default]
  Patch,
  Minor,
  Major,
  Never,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Access {
  #[default]
  Public,
  Restricted,
}

impl Access {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Public => "public",
      Self::Restricted => "restricted",
    }
  }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PackageConfig {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub pre_release: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct DeltConfig {
  pub config_version: u32,
  pub base_branch: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub packages: Option<Vec<String>>,
  #[serde(
    deserialize_with = "unique_groups",
    skip_serializing_if = "IndexMap::is_empty"
  )]
  pub fixed: IndexMap<String, Vec<String>>,
  #[serde(
    deserialize_with = "unique_groups",
    skip_serializing_if = "IndexMap::is_empty"
  )]
  pub linked: IndexMap<String, Vec<String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub package: Option<PackageConfig>,
  pub generate_packages_changelog: bool,
  pub generate_global_changelog: bool,
  pub update_internal_dependencies: InternalDepUpdate,
  pub access: Access,
  pub sync_cargo_toml: bool,
}

fn unique_groups<'de, D>(
  deserializer: D,
) -> std::result::Result<IndexMap<String, Vec<String>>, D::Error>
where
  D: serde::Deserializer<'de>,
{
  struct Groups;
  impl<'de> serde::de::Visitor<'de> for Groups {
    type Value = IndexMap<String, Vec<String>>;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
      formatter.write_str("named package groups")
    }

    fn visit_map<M: serde::de::MapAccess<'de>>(
      self,
      mut map: M,
    ) -> std::result::Result<Self::Value, M::Error> {
      let mut groups = IndexMap::new();
      while let Some((name, members)) = map.next_entry::<String, Vec<String>>()? {
        if groups.insert(name.clone(), members).is_some() {
          return Err(serde::de::Error::custom(format!(
            "Duplicate group name {name}"
          )));
        }
      }
      Ok(groups)
    }
  }
  deserializer.deserialize_map(Groups)
}

impl Default for DeltConfig {
  fn default() -> Self {
    Self {
      config_version: 2,
      base_branch: "main".into(),
      packages: None,
      fixed: IndexMap::new(),
      linked: IndexMap::new(),
      package: None,
      generate_packages_changelog: true,
      generate_global_changelog: false,
      update_internal_dependencies: InternalDepUpdate::Patch,
      access: Access::Public,
      sync_cargo_toml: false,
    }
  }
}

pub fn config_error(path: &Path, error: impl std::fmt::Display) -> DeltError {
  DeltError::Config(format!("{}: {error}", path.display()))
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
  let content = fs::read_to_string(path).map_err(|error| config_error(path, error))?;
  serde_json::from_str(&content).map_err(|error| config_error(path, error))
}

pub fn json_bytes(value: &impl Serialize) -> Result<Vec<u8>> {
  let mut bytes = serde_json::to_vec_pretty(value)?;
  bytes.push(b'\n');
  Ok(bytes)
}

pub fn validate_tag(tag: &str) -> Result<()> {
  if !tag.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
    || !tag
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    || tag == "latest"
    || semver::VersionReq::parse(tag.strip_prefix(['v', 'V']).unwrap_or(tag)).is_ok()
  {
    return Err(DeltError::Version(format!(
      "Invalid pre-release tag {tag:?}"
    )));
  }
  Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
  Group,
  Package,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
  pub kind: TargetKind,
  pub name: String,
}

impl Target {
  pub fn selector(&self) -> &'static str {
    match self.kind {
      TargetKind::Group => "--group",
      TargetKind::Package => "--package",
    }
  }
}

pub struct Group {
  pub target: Target,
  pub fixed: bool,
  pub members: Vec<String>,
}

pub struct Project {
  pub workspace: Workspace,
  pub config: DeltConfig,
  pub groups: Vec<Group>,
  pub packages: IndexMap<String, PackageConfig>,
}

impl Project {
  /// Load the root config and the managed packages from a workspace directory.
  pub fn load(start: &Path) -> Result<Self> {
    let root = find_workspace_root(start)?;
    let path = root.join(CONFIG_PATH);
    if !path.exists() {
      return Err(config_error(&path, "Run `delt init` or `delt migrate`."));
    }
    let config: DeltConfig = read_json(&path)?;
    Self::from_config(load_workspace(&root)?, config)
  }

  pub fn from_config(workspace: Workspace, config: DeltConfig) -> Result<Self> {
    let path = workspace.root.join(CONFIG_PATH);
    if config.config_version != 2 {
      return Err(config_error(
        &path,
        "Expected configVersion 2. Run `delt migrate`.",
      ));
    }
    if config.package.is_some() && !workspace.is_solo() {
      return Err(config_error(
        &path,
        "`package` is only supported for a package at the workspace root.",
      ));
    }
    let mut packages = IndexMap::new();
    let patterns = config
      .packages
      .as_ref()
      .map(|paths| {
        paths
          .iter()
          .map(|pattern| Pattern::new(pattern).map_err(|error| config_error(&path, error)))
          .collect::<Result<Vec<_>>>()
      })
      .transpose()?;
    for (name, package) in &workspace.packages {
      let relative = package
        .dir
        .strip_prefix(&workspace.root)
        .expect("workspace package path");
      let relative = if relative.as_os_str().is_empty() {
        Path::new(".")
      } else {
        relative
      };
      if patterns.as_ref().is_some_and(|patterns| {
        !patterns.iter().any(|pattern| {
          pattern.matches_path_with(
            relative,
            MatchOptions {
              require_literal_separator: true,
              ..MatchOptions::new()
            },
          )
        })
      }) {
        continue;
      }
      let package_path = package.dir.join(PACKAGE_CONFIG_PATH);
      let settings: PackageConfig = if workspace.is_solo() {
        config.package.clone().unwrap_or_default()
      } else if package_path.exists() {
        read_json(&package_path)?
      } else {
        PackageConfig::default()
      };
      if let Some(tag) = &settings.pre_release {
        validate_tag(tag).map_err(|error| {
          config_error(
            if workspace.is_solo() {
              &path
            } else {
              &package_path
            },
            error,
          )
        })?;
      }
      packages.insert(name.clone(), settings);
    }
    if packages.is_empty() {
      return Err(config_error(&path, "No managed workspace packages."));
    }
    let mut groups = Vec::new();
    let mut assigned = std::collections::HashSet::new();
    for (fixed, definitions) in [(true, &config.fixed), (false, &config.linked)] {
      for (name, patterns) in definitions {
        if name.trim().is_empty()
          || groups
            .iter()
            .any(|group: &Group| &group.target.name == name)
        {
          return Err(config_error(
            &path,
            format!("Invalid or duplicate group name {name:?}."),
          ));
        }
        let members = resolve_patterns(patterns, packages.keys().map(String::as_str))
          .map_err(|error| config_error(&path, format!("Group {name}: {error}")))?;
        if members.is_empty() {
          return Err(config_error(&path, format!("Group {name} has no members.")));
        }
        for member in &members {
          if !assigned.insert(member.clone()) {
            return Err(config_error(
              &path,
              format!("{member} belongs to more than one group."),
            ));
          }
        }
        groups.push(Group {
          target: Target {
            kind: TargetKind::Group,
            name: name.clone(),
          },
          fixed,
          members,
        });
      }
    }
    for name in packages.keys().filter(|name| !assigned.contains(*name)) {
      groups.push(Group {
        target: Target {
          kind: TargetKind::Package,
          name: name.clone(),
        },
        fixed: false,
        members: vec![name.clone()],
      });
    }
    Ok(Self {
      workspace,
      config,
      groups,
      packages,
    })
  }

  pub fn root(&self) -> &Path {
    &self.workspace.root
  }

  /// The only package in a single-package repository, used to read `bump:` shorthand.
  pub fn solo_package(&self) -> Option<&str> {
    self
      .workspace
      .is_solo()
      .then(|| self.packages.keys().next().map(String::as_str))
      .flatten()
  }

  pub fn package_dir(&self, name: &str) -> &Path {
    &self.workspace.packages[name].dir
  }

  pub fn current_package(&self, cwd: &Path) -> Option<&str> {
    self
      .packages
      .keys()
      .filter(|name| cwd.starts_with(self.package_dir(name)))
      .max_by_key(|name| self.package_dir(name).components().count())
      .map(String::as_str)
  }

  pub fn settings_path(&self, name: &str) -> PathBuf {
    if self.workspace.is_solo() {
      self.root().join(CONFIG_PATH)
    } else {
      self.package_dir(name).join(PACKAGE_CONFIG_PATH)
    }
  }
}

pub fn resolve_patterns<'a>(
  patterns: &[String],
  names: impl Iterator<Item = &'a str>,
) -> Result<Vec<String>> {
  let names: Vec<_> = names.collect();
  let mut included = Vec::new();
  let mut excluded = Vec::new();
  for pattern in patterns {
    let (pattern, destination) = match pattern.strip_prefix('!') {
      Some(pattern) => (pattern, &mut excluded),
      None => (pattern.as_str(), &mut included),
    };
    let glob = Pattern::new(pattern).map_err(|error| DeltError::Config(error.to_string()))?;
    let matches: Vec<_> = names
      .iter()
      .copied()
      .filter(|name| glob.matches(name))
      .collect();
    if matches.is_empty() && !pattern.contains(['*', '?', '[']) {
      return Err(DeltError::Config(format!("Unknown package {pattern:?}.")));
    }
    destination.extend(matches);
  }
  Ok(
    names
      .into_iter()
      .filter(|name| included.contains(name) && !excluded.contains(name))
      .map(str::to_owned)
      .collect(),
  )
}

#[cfg(test)]
mod tests {
  use super::validate_tag;

  #[test]
  fn rejects_tags_npm_reads_as_ranges() {
    assert!(validate_tag("beta").is_ok());
    assert!(validate_tag("v1beta").is_ok());
    assert!(validate_tag("v8-canary").is_ok());
    assert!(validate_tag("v1").is_err());
    assert!(validate_tag("V2").is_err());
    assert!(validate_tag("v1.2.3").is_err());
  }
}
