use crate::changeset::BumpType;
use crate::config::{InternalDepUpdate, Project, Target};
use crate::error::{DeltError, Result};
use crate::registry::Registry;
use crate::workspace::{DependencyKind, compute_new_range};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyUpdate {
  pub package: String,
  pub dependency: String,
  pub kind: DependencyKind,
  pub old_range: String,
  pub new_range: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Requirement {
  pub package: String,
  pub dependency: String,
  pub range: String,
  pub target: Option<Target>,
}

pub fn check_requirements(
  project: &Project,
  requirements: &[Requirement],
  registry: &mut Registry,
) -> Vec<String> {
  let mut blockers = Vec::new();
  for requirement in requirements {
    let package = &project.workspace.packages[&requirement.package];
    let dependency = &project.workspace.packages[&requirement.dependency];
    let reason = match registry.contains(
      &package.dir,
      &requirement.dependency,
      &requirement.range,
      dependency.package_json.publish_setting("registry"),
    ) {
      Ok(true) => continue,
      Ok(false) => match &requirement.target {
        Some(target) => format!(
          "Publish {} first. {} needs {}@{}.",
          target.name, requirement.package, requirement.dependency, requirement.range
        ),
        None => format!(
          "{} needs {}@{}, which is unavailable in npm.",
          requirement.package, requirement.dependency, requirement.range
        ),
      },
      Err(error) => format!(
        "{} needs {}@{}. {error}",
        requirement.package, requirement.dependency, requirement.range
      ),
    };
    blockers.push(reason);
  }
  blockers
}

pub fn should_update(policy: InternalDepUpdate, bump: BumpType) -> bool {
  match policy {
    InternalDepUpdate::Never => false,
    InternalDepUpdate::Always | InternalDepUpdate::Patch => true,
    InternalDepUpdate::Minor => bump >= BumpType::Minor,
    InternalDepUpdate::Major => bump == BumpType::Major,
  }
}

pub fn updated_range(spec: &str, old: &Version, new: &Version) -> String {
  let (prefix, range) = alias(spec);
  match range {
    Some(range) => format!("{prefix}{}", compute_new_range(range, old, new)),
    None => compute_new_range(spec, old, new),
  }
}

fn alias(spec: &str) -> (&str, Option<&str>) {
  if let Some((name, range)) = spec
    .strip_prefix("workspace:")
    .and_then(|inner| inner.rsplit_once('@'))
    && !name.is_empty()
  {
    let prefix = &spec[..spec.len() - range.len()];
    return (prefix, Some(range));
  }
  if let Some((name, range)) = spec
    .strip_prefix("npm:")
    .and_then(|inner| inner.rsplit_once('@'))
    && !name.is_empty()
  {
    let prefix = &spec[..spec.len() - range.len()];
    return (prefix, Some(range));
  }
  (spec, None)
}

pub fn dependency_name(
  project: &Project,
  package: &str,
  key: &str,
  spec: &str,
) -> Result<Option<String>> {
  if let Some(relative) = spec
    .strip_prefix("workspace:")
    .filter(|spec| spec.starts_with('.'))
  {
    let mut directory = project.package_dir(package).to_path_buf();
    for component in Path::new(relative).components() {
      match component {
        Component::ParentDir => {
          directory.pop();
        }
        Component::Normal(name) => directory.push(name),
        Component::CurDir => {}
        _ => break,
      }
    }
    return project
      .workspace
      .packages
      .iter()
      .find(|(_, package)| package.dir == directory)
      .map(|(name, _)| Some(name.clone()))
      .ok_or_else(|| {
        DeltError::Bump(format!(
          "{package}: {key} points to an unknown workspace package ({spec})."
        ))
      });
  }
  let (prefix, alias_range) = alias(spec);
  let name = if alias_range.is_some() {
    prefix
      .trim_end_matches('@')
      .trim_start_matches("workspace:")
      .trim_start_matches("npm:")
  } else {
    key
  };
  if project.workspace.packages.contains_key(name) {
    return Ok(Some(name.to_owned()));
  }
  if spec.starts_with("workspace:") {
    return Err(DeltError::Bump(format!(
      "{package}: {key} points to an unknown workspace package ({spec})."
    )));
  }
  Ok(None)
}

pub fn published_range(spec: &str, version: &Version) -> String {
  let (_, aliased_range) = alias(spec);
  let range = aliased_range.unwrap_or_else(|| spec.strip_prefix("workspace:").unwrap_or(spec));
  if !spec.starts_with("workspace:") {
    return range.into();
  }
  match range {
    "*" => version.to_string(),
    "^" | "~" => format!("{range}{version}"),
    range if range.starts_with('.') => version.to_string(),
    range => range.into(),
  }
}

pub fn matches_version(range: &str, version: &Version) -> bool {
  range.split("||").any(|range| {
    let range = range.trim();
    if let Ok(exact) = Version::parse(range) {
      return exact == *version;
    }
    let normalized = if let Some((minimum, maximum)) = range.split_once(" - ") {
      format!(">={minimum}, <={maximum}")
    } else if range.is_empty() {
      "*".into()
    } else {
      let mut comparators: Vec<String> = Vec::new();
      for token in range
        .split(|character: char| character.is_whitespace() || character == ',')
        .filter(|token| !token.is_empty())
      {
        if let Some(previous) = comparators.last_mut()
          && matches!(previous.as_str(), "<" | "<=" | ">" | ">=" | "=" | "^" | "~")
        {
          previous.push_str(token);
        } else if token.starts_with(|character: char| character.is_ascii_digit()) {
          comparators.push(format!("={token}"));
        } else {
          comparators.push(token.into());
        }
      }
      comparators.join(", ")
    };
    VersionReq::parse(&normalized).is_ok_and(|requirement| requirement.matches(version))
  })
}
