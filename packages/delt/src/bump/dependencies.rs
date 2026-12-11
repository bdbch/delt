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
  if spec.starts_with("npm:") && range.is_none() {
    return spec.to_owned();
  }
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

/// Package name of an npm alias target such as `external`, `external@^1` or `@scope/pkg@1`.
fn alias_target(target: &str) -> &str {
  let version_at = target
    .char_indices()
    .skip(1)
    .find(|(_, c)| *c == '@')
    .map(|(i, _)| i);
  version_at.map_or(target, |index| &target[..index])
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
  let name = if let Some(target) = spec.strip_prefix("npm:") {
    alias_target(target)
  } else if spec.starts_with("workspace:") {
    let (prefix, alias_range) = alias(spec);
    if alias_range.is_some() {
      prefix
        .trim_end_matches('@')
        .trim_start_matches("workspace:")
    } else {
      key
    }
  } else if spec.contains(':') || spec.contains('/') {
    // file:, link:, git, tarball URLs and GitHub shorthands do not resolve to a workspace package.
    return Ok(None);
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
  if spec.starts_with("npm:") && aliased_range.is_none() {
    return "latest".into();
  }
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

/// npm accepts a `v` before version numbers, as in `v1.2.3` or `>=v1.0.0`.
fn strip_version_prefix(range: &str) -> String {
  range
    .split(' ')
    .map(|token| {
      let operator = token.len() - token.trim_start_matches(['<', '>', '=', '^', '~']).len();
      let (operator_text, rest) = token.split_at(operator);
      match rest.strip_prefix(['v', 'V']) {
        Some(version) if version.starts_with(|c: char| c.is_ascii_digit()) => {
          format!("{operator_text}{version}")
        }
        _ => token.to_owned(),
      }
    })
    .collect::<Vec<_>>()
    .join(" ")
}

pub fn matches_version(range: &str, version: &Version) -> bool {
  range.split("||").any(|range| {
    let range = strip_version_prefix(range.trim());
    let range = range.as_str();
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

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn reads_alias_targets_with_and_without_versions() {
    assert_eq!(alias_target("external"), "external");
    assert_eq!(alias_target("external@^1"), "external");
    assert_eq!(alias_target("@scope/pkg"), "@scope/pkg");
    assert_eq!(alias_target("@scope/pkg@1.0.0"), "@scope/pkg");
  }

  #[test]
  fn accepts_npm_v_prefixes() {
    let version = Version::parse("1.2.3").unwrap();
    assert!(matches_version("v1.2.3", &version));
    assert!(matches_version(">=v1.0.0 <v2.0.0", &version));
    assert!(!matches_version("v1.2.4", &version));
  }

  #[test]
  fn resolves_versionless_npm_alias_to_latest() {
    let version = Version::parse("1.0.0").unwrap();
    let next = Version::parse("1.0.1").unwrap();
    assert_eq!(published_range("npm:external", &version), "latest");
    assert_eq!(published_range("npm:external@^1.0.0", &version), "^1.0.0");
    assert_eq!(
      updated_range("npm:lib-1.0.0", &version, &next),
      "npm:lib-1.0.0"
    );
  }
}
