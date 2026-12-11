use crate::changeset::BumpType;
use crate::prerelease::base;
use indexmap::IndexMap;
use semver::Version;

/// Collect the changelog items of every pre-release of `stable`, oldest first.
///
/// Pre-releases consume their changesets. A stable promotion reads their text back from
/// the package changelog so the stable entry lists everything that shipped since the last stable.
pub fn prerelease_changes(changelog: &str, stable: &Version) -> IndexMap<BumpType, Vec<String>> {
  let mut changes: IndexMap<BumpType, Vec<String>> = IndexMap::new();
  let content = format!("\n{changelog}");
  // Changelogs list the newest version first.
  for section in content
    .split("\n## ")
    .skip(1)
    .collect::<Vec<_>>()
    .into_iter()
    .rev()
  {
    let (heading, body) = section.split_once('\n').unwrap_or((section, ""));
    if !is_prerelease_of(heading, stable) {
      continue;
    }
    for (bump, item) in items(body) {
      changes.entry(bump).or_default().push(item);
    }
  }
  changes
}

fn is_prerelease_of(heading: &str, stable: &Version) -> bool {
  heading
    .trim()
    .strip_prefix('v')
    .and_then(|version| Version::parse(version).ok())
    .is_some_and(|version| !version.pre.is_empty() && base(&version) == *stable)
}

/// Parse the list items under each `### <Type> Changes` heading.
fn items(body: &str) -> Vec<(BumpType, String)> {
  let mut items: Vec<(BumpType, String)> = Vec::new();
  let mut bump = None;
  let mut open = false;
  for line in body.lines() {
    if let Some(heading) = line.strip_prefix("### ") {
      bump = bump_for(heading.trim());
      open = false;
    } else if let Some(bump) = bump
      && let Some(text) = line.strip_prefix("- ")
    {
      items.push((bump, text.to_owned()));
      open = true;
    } else if open && (line.is_empty() || line.starts_with("  ")) {
      let (_, item) = items.last_mut().expect("open item");
      item.push('\n');
      item.push_str(line.strip_prefix("  ").unwrap_or(line));
    }
  }
  for (_, item) in &mut items {
    item.truncate(item.trim_end().len());
  }
  items
}

fn bump_for(heading: &str) -> Option<BumpType> {
  match heading {
    "Major Changes" => Some(BumpType::Major),
    "Minor Changes" => Some(BumpType::Minor),
    "Patch Changes" => Some(BumpType::Patch),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const CHANGELOG: &str = "# Changelog

## v1.3.0-beta.2

### Patch Changes

- Fix preview crash
  on empty documents

  Second paragraph.

## v1.3.0-beta.1

### Minor Changes

- Add preview support

### Patch Changes

- Fix typo

## v1.2.3

### Patch Changes

- Older stable fix
";

  #[test]
  fn collects_prereleases_of_the_same_base_oldest_first() {
    let changes = prerelease_changes(CHANGELOG, &Version::new(1, 3, 0));
    assert_eq!(changes[&BumpType::Minor], vec!["Add preview support"]);
    assert_eq!(
      changes[&BumpType::Patch],
      vec![
        "Fix typo",
        "Fix preview crash\non empty documents\n\nSecond paragraph."
      ]
    );
  }

  #[test]
  fn ignores_stable_entries_and_other_bases() {
    let changes = prerelease_changes(CHANGELOG, &Version::new(1, 2, 3));
    assert!(changes.is_empty());
  }
}
