use super::dependencies::{
  DependencyUpdate, Requirement, check_requirements, dependency_name, matches_version,
  published_range, should_update, updated_range,
};
use crate::changeset::{BumpType, Changeset, discover};
use crate::config::{Project, Target};
use crate::error::{DeltError, Result};
use crate::prerelease::{needs_release, next, skip_used};
use crate::registry::Registry;
use crate::release::Manifest;
use crate::workspace::DependencyKind;
use indexmap::IndexMap;
use semver::Version;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedPackage {
  pub name: String,
  pub old_version: Version,
  pub version: Version,
  pub bump: Option<BumpType>,
  pub changesets: Vec<Changeset>,
  pub reasons: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
  pub target: Target,
  pub packages: Vec<PlannedPackage>,
  pub dependency_updates: Vec<DependencyUpdate>,
  pub requirements: Vec<Requirement>,
  pub blockers: Vec<String>,
}

impl Plan {
  pub fn print(&self) {
    println!("{} {}", self.target.selector(), self.target.name);
    for package in &self.packages {
      println!(
        "  {}: {} -> {}",
        package.name, package.old_version, package.version
      );
      for reason in &package.reasons {
        println!("    {reason}");
      }
    }
    for change in &self.dependency_updates {
      println!(
        "  {}: {} {} -> {}",
        change.package, change.dependency, change.old_range, change.new_range
      );
    }
    for blocker in &self.blockers {
      println!("  Blocked: {blocker}");
    }
  }
}

struct Dependency<'a> {
  package: &'a str,
  key: &'a str,
  name: String,
  spec: &'a str,
  kind: DependencyKind,
}

/// Plan all active targets together so dependency changes can activate other targets.
pub fn plan(project: &Project, history: &[Manifest], registry: &mut Registry) -> Result<Vec<Plan>> {
  let consumed: HashSet<_> = history
    .iter()
    .flat_map(|manifest| manifest.leftover_changesets(project))
    .collect();
  let solo_package = project
    .workspace
    .is_solo()
    .then(|| project.packages.keys().next().map(String::as_str))
    .flatten();
  let mut by_package: HashMap<String, Vec<Changeset>> = HashMap::new();
  for file in discover(project.root(), solo_package)? {
    if consumed.contains(&file.path) {
      continue;
    }
    for (package, bump) in file.entries {
      if !project.packages.contains_key(&package) {
        return Err(DeltError::ReleaseFile(format!(
          "{}: Unknown managed package {package:?}.",
          file.path.display()
        )));
      }
      by_package.entry(package).or_default().push(Changeset {
        path: file.path.clone(),
        bump,
        body: file.body.clone(),
      });
    }
  }
  let mut inputs = IndexMap::new();
  let mut versions = IndexMap::new();
  // Report a missing version only when a release needs it, so one unrelated package cannot block others.
  let mut invalid_versions = HashMap::new();
  for (name, settings) in &project.packages {
    let changesets = by_package.remove(name).unwrap_or_default();
    let bump = changesets.iter().map(|changeset| changeset.bump).max();
    let pending = match project.workspace.packages[name]
      .package_json
      .semver_version()
    {
      Ok(version) => {
        let pending = needs_release(&version, settings.pre_release.as_deref());
        versions.insert(name.clone(), version);
        pending
      }
      Err(error) => {
        invalid_versions.insert(name.clone(), format!("{name}: {error}"));
        false
      }
    };
    inputs.insert(name.clone(), (changesets, bump, pending));
  }
  let version_of = |name: &str| -> Result<&Version> {
    versions
      .get(name)
      .ok_or_else(|| DeltError::Version(invalid_versions[name].clone()))
  };
  let mut used: HashMap<&str, Vec<&Version>> = HashMap::new();
  for package in history.iter().flat_map(|manifest| &manifest.packages) {
    used
      .entry(package.name.as_str())
      .or_default()
      .push(&package.version);
  }
  let owners: HashMap<_, _> = project
    .groups
    .iter()
    .enumerate()
    .flat_map(|(index, group)| {
      group
        .members
        .iter()
        .map(move |member| (member.as_str(), index))
    })
    .collect();
  let mut dependencies = Vec::new();
  for name in project.packages.keys() {
    for (kind, field) in project.workspace.packages[name]
      .package_json
      .dependency_fields()
    {
      for (key, spec) in field {
        if let Some(dependency) = dependency_name(project, name, key, spec)? {
          dependencies.push(Dependency {
            package: name,
            key,
            name: dependency,
            spec,
            kind,
          });
        }
      }
    }
  }
  let history_by_version: HashMap<_, _> = history
    .iter()
    .flat_map(|manifest| &manifest.packages)
    .map(|package| ((package.name.as_str(), &package.version), package))
    .collect();
  let mut historical = HashMap::new();
  for (name, version) in &versions {
    let mut releases = Vec::new();
    let mut current = version;
    while let Some(package) = history_by_version.get(&(name.as_str(), current)) {
      if package.old_version == *current || releases.contains(package) {
        break;
      }
      releases.push(*package);
      current = &package.old_version;
    }
    releases.reverse();
    historical.insert(name.as_str(), releases);
  }
  let calculate =
    |derived: &HashSet<String>| -> Result<IndexMap<String, (Version, Option<BumpType>)>> {
      let mut planned = IndexMap::new();
      for group in &project.groups {
        let tag = |name: &str| project.packages[name].pre_release.as_deref();
        let first = &group.members[0];
        if group.fixed && group.members.iter().any(|name| tag(name) != tag(first)) {
          return Err(DeltError::Config(format!(
            "Fixed group {} must use the same pre-release setting for every member.",
            group.target.name
          )));
        }
        let bump = group
          .members
          .iter()
          .filter_map(|name| {
            inputs[name]
              .1
              .or_else(|| derived.contains(name).then_some(BumpType::Patch))
          })
          .max();
        if bump.is_none() && !group.members.iter().any(|name| inputs[name].2) {
          continue;
        }
        let used_by = |name: &str| used.get(name).into_iter().flatten().copied();
        if group.fixed {
          let members = group
            .members
            .iter()
            .map(|name| version_of(name))
            .collect::<Result<Vec<_>>>()?;
          let highest = members.iter().copied().max().expect("group members");
          let target = skip_used(
            next(highest, bump, tag(first))?,
            group.members.iter().flat_map(|name| used_by(name)),
          )?;
          for (name, version) in group.members.iter().zip(members) {
            if target != *version {
              planned.insert(name.clone(), (target.clone(), bump));
            }
          }
        } else {
          for name in &group.members {
            if bump.is_some() || inputs[name].2 {
              let version = skip_used(next(version_of(name)?, bump, tag(name))?, used_by(name))?;
              planned.insert(name.clone(), (version, bump));
            }
          }
        }
      }
      Ok(planned)
    };
  let mut derived = HashSet::new();
  let (planned, updates) = loop {
    let planned = calculate(&derived)?;
    let mut updates = Vec::new();
    let mut added = false;
    for dependency in &dependencies {
      let mut range = dependency.spec.to_owned();
      let mut advance = |old: &Version, version: &Version, bump: Option<BumpType>| {
        if should_update(
          project.config.update_internal_dependencies,
          bump.unwrap_or(BumpType::Patch),
        ) {
          range = updated_range(&range, old, version);
        }
      };
      if let Some(releases) = historical.get(dependency.name.as_str()) {
        for package in releases {
          advance(&package.old_version, &package.version, package.bump);
        }
      }
      if let Some((version, bump)) = planned.get(&dependency.name) {
        advance(&versions[&dependency.name], version, *bump);
      }
      if range == dependency.spec {
        continue;
      }
      added |= derived.insert(dependency.package.to_owned());
      updates.push(DependencyUpdate {
        package: dependency.package.into(),
        dependency: dependency.key.into(),
        kind: dependency.kind,
        old_range: dependency.spec.into(),
        new_range: range,
      });
    }
    if !added {
      break (planned, updates);
    }
  };

  let mut plans: Vec<_> = project
    .groups
    .iter()
    .map(|group| Plan {
      target: group.target.clone(),
      packages: group
        .members
        .iter()
        .filter_map(|name| {
          let (version, bump) = planned.get(name)?;
          let (changesets, _, _) = &inputs[name];
          let reasons = updates
            .iter()
            .filter(|update| update.package == *name)
            .map(|update| format!("Update {} to {}.", update.dependency, update.new_range))
            .collect();
          let changesets = changesets
            .iter()
            .cloned()
            .map(|mut changeset| {
              changeset.path = changeset
                .path
                .strip_prefix(project.root())
                .expect("changeset inside workspace")
                .into();
              changeset
            })
            .collect();
          Some(PlannedPackage {
            name: name.clone(),
            old_version: versions[name].clone(),
            version: version.clone(),
            bump: *bump,
            changesets,
            reasons,
          })
        })
        .collect(),
      dependency_updates: Vec::new(),
      requirements: Vec::new(),
      blockers: Vec::new(),
    })
    .collect();
  for update in updates {
    if planned.contains_key(&update.package) {
      plans[owners[update.package.as_str()]]
        .dependency_updates
        .push(update);
    }
  }

  let mut edges = vec![Vec::new(); plans.len()];
  for dependency in dependencies {
    if dependency.kind == DependencyKind::Dev
      || !planned.contains_key(dependency.package)
      || project.workspace.packages[dependency.package]
        .package_json
        .private
        == Some(true)
    {
      continue;
    }
    let owner = owners[dependency.package];
    let dependency_owner = owners.get(dependency.name.as_str()).copied();
    let next = planned.get(&dependency.name);
    let other_package = &project.workspace.packages[&dependency.name].package_json;
    if other_package.private == Some(true) {
      plans[owner].blockers.push(format!(
        "{} depends on private package {}.",
        dependency.package, dependency.name
      ));
      continue;
    }
    let spec = plans[owner]
      .dependency_updates
      .iter()
      .find(|update| {
        update.package == dependency.package
          && update.dependency == dependency.key
          && update.kind == dependency.kind
      })
      .map(|update| update.new_range.as_str())
      .unwrap_or(dependency.spec);
    let current = other_package.semver_version()?;
    let version = if dependency_owner == Some(owner) {
      next.map(|(version, _)| version).unwrap_or(&current)
    } else {
      &current
    };
    let range = published_range(spec, version);
    if dependency_owner == Some(owner) && next.is_some() && matches_version(&range, version) {
      continue;
    }
    let target = dependency_owner
      .filter(|index| *index != owner && next.is_some())
      .map(|index| project.groups[index].target.clone());
    let requirement = Requirement {
      package: dependency.package.into(),
      dependency: dependency.name,
      range,
      target,
    };
    if plans[owner].requirements.contains(&requirement) {
      continue;
    }
    let blockers = check_requirements(project, std::slice::from_ref(&requirement), registry);
    if !blockers.is_empty() && requirement.target.is_some() {
      edges[owner].push(dependency_owner.expect("dependency target"));
    }
    plans[owner].requirements.push(requirement);
    plans[owner].blockers.extend(blockers);
  }
  for (index, plan) in plans.iter_mut().enumerate() {
    let mut pending = edges[index].clone();
    let mut visited = HashSet::new();
    while let Some(next) = pending.pop() {
      if next == index {
        plan.blockers.push(format!("Unpublished dependency cycle involving {}. Adjust the dependency ranges or group membership.", plan.target.name));
        break;
      }
      if visited.insert(next) {
        pending.extend(edges[next].iter().copied());
      }
    }
  }
  plans.retain(|plan| !plan.packages.is_empty());
  Ok(plans)
}
