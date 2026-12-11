use crate::changeset::BumpType;
use crate::error::{DeltError, Result};
use crate::version_bump::bump_version;
use semver::{Prerelease, Version};

pub fn base(version: &Version) -> Version {
  Version::new(version.major, version.minor, version.patch)
}

pub fn series(version: &Version) -> Option<(&str, u64)> {
  let (tag, count) = version.pre.as_str().rsplit_once('.')?;
  Some((tag, count.parse().ok()?))
}

pub fn needs_release(version: &Version, tag: Option<&str>) -> bool {
  !version.pre.is_empty() && (tag.is_none() || tag != series(version).map(|(tag, _)| tag))
}

/// Move a pre-release counter past every counter already used for the same base and tag.
pub fn skip_used<'a>(
  mut version: Version,
  used: impl IntoIterator<Item = &'a Version>,
) -> Result<Version> {
  let Some((tag, count)) = series(&version).map(|(tag, count)| (tag.to_owned(), count)) else {
    return Ok(version);
  };
  let highest = used
    .into_iter()
    .filter(|used| base(used) == base(&version))
    .filter_map(|used| {
      series(used)
        .filter(|(used_tag, _)| *used_tag == tag)
        .map(|(_, count)| count)
    })
    .max();
  if let Some(highest) = highest.filter(|highest| *highest >= count) {
    let count = highest
      .checked_add(1)
      .ok_or_else(|| DeltError::Version(format!("Pre-release counter overflow for {version}.")))?;
    version.pre = Prerelease::new(&format!("{tag}.{count}"))?;
  }
  Ok(version)
}

/// Compute the next version using the checked-in version as the pre-release state.
pub fn next(version: &Version, bump: Option<BumpType>, tag: Option<&str>) -> Result<Version> {
  let mut result = base(version);
  if (version.pre.is_empty() || tag.is_none())
    && let Some(bump) = bump
  {
    result = bump_version(&result, bump);
  }
  if let Some(tag) = tag {
    let count = match series(version) {
      Some((current, count)) if current == tag => count.checked_add(1).ok_or_else(|| {
        DeltError::Version(format!("Pre-release counter overflow for {version}."))
      })?,
      _ => 1,
    };
    result.pre = Prerelease::new(&format!("{tag}.{count}"))?;
  }
  Ok(result)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn skips_counters_used_by_earlier_releases() {
    let used = [
      Version::parse("1.3.0-beta.1").unwrap(),
      Version::parse("1.3.0-rc.1").unwrap(),
    ];
    let next = Version::parse("1.3.0-beta.1").unwrap();
    assert_eq!(skip_used(next, &used).unwrap().to_string(), "1.3.0-beta.2");
    let fresh = Version::parse("1.4.0-beta.1").unwrap();
    assert_eq!(skip_used(fresh, &used).unwrap().to_string(), "1.4.0-beta.1");
  }
}
