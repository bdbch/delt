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
