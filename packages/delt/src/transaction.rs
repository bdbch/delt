use crate::error::{DeltError, Result};
use indexmap::IndexMap;
use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

/// Serialize local mutations across processes without adding a workspace file.
pub fn lock(root: &Path) -> Result<File> {
  let file = OpenOptions::new()
    .create(true)
    .truncate(false)
    .read(true)
    .write(true)
    .open(lock_path(root)?)?;
  file.lock()?;
  Ok(file)
}

/// Git metadata gives every process the same path for a checkout, unlike `TMPDIR`.
fn lock_path(root: &Path) -> Result<PathBuf> {
  let output = std::process::Command::new("git")
    .args([
      "rev-parse",
      "--path-format=absolute",
      "--git-path",
      "delt.lock",
    ])
    .current_dir(root)
    .output();
  if let Ok(output) = output
    && output.status.success()
  {
    #[cfg(unix)]
    {
      use std::os::unix::ffi::OsStringExt;
      let mut bytes = output.stdout;
      while bytes
        .last()
        .is_some_and(|byte| matches!(byte, b'\n' | b'\r'))
      {
        bytes.pop();
      }
      return Ok(PathBuf::from(std::ffi::OsString::from_vec(bytes)));
    }
    #[cfg(not(unix))]
    return Ok(PathBuf::from(
      String::from_utf8_lossy(&output.stdout).trim_end_matches(['\r', '\n']),
    ));
  }
  let mut key = DefaultHasher::new();
  root.canonicalize()?.hash(&mut key);
  Ok(std::env::temp_dir().join(format!("delt-workspace-{:016x}.lock", key.finish())))
}

pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
  match fs::symlink_metadata(path) {
    Ok(metadata) if metadata.is_file() => fs::read(path).map(Some).map_err(Into::into),
    Ok(_) => Err(DeltError::Other(format!(
      "{}: Expected a regular file.",
      path.display()
    ))),
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
    Err(error) => Err(error.into()),
  }
}

#[derive(Default)]
pub struct Transaction {
  changes: IndexMap<PathBuf, Option<Vec<u8>>>,
}

impl Transaction {
  pub fn write(&mut self, path: PathBuf, content: impl Into<Vec<u8>>) {
    self.changes.insert(path, Some(content.into()));
  }

  pub fn remove(&mut self, path: PathBuf) {
    self.changes.insert(path, None);
  }

  pub fn paths(&self) -> impl Iterator<Item = &Path> {
    self.changes.keys().map(PathBuf::as_path)
  }

  /// Stage every replacement before changing files. Restore applied files on an I/O error.
  pub fn commit(self) -> Result<()> {
    let mut staged = Vec::new();
    for (path, replacement) in self.changes {
      let original = read_optional(&path)?;
      let backup = original
        .as_deref()
        .map(|bytes| stage(&path, bytes))
        .transpose()?;
      let replacement = replacement
        .as_deref()
        .map(|bytes| stage(&path, bytes))
        .transpose()?;
      if backup.is_some() || replacement.is_some() {
        staged.push((path, replacement, backup));
      }
    }
    staged.sort_by_key(|(_, replacement, _)| replacement.is_none());
    let mut applied: Vec<(PathBuf, Option<NamedTempFile>)> = Vec::new();
    for (path, replacement, backup) in staged {
      let outcome = install(&path, replacement);
      if let Err(error) = outcome {
        let mut recovery = Vec::new();
        for (path, backup) in applied.into_iter().rev() {
          if let Err(error) = install(&path, backup) {
            recovery.push(format!("{}: {error}", path.display()));
          }
        }
        let detail = if recovery.is_empty() {
          String::new()
        } else {
          format!(" Restore failed for {}.", recovery.join(", "))
        };
        return Err(DeltError::Other(format!(
          "{}: {error}.{detail}",
          path.display()
        )));
      }
      applied.push((path, backup));
    }
    Ok(())
  }
}

fn stage(path: &Path, bytes: &[u8]) -> Result<NamedTempFile> {
  let directory = path.parent().expect("transaction file parent");
  fs::create_dir_all(directory)?;
  let mut file = NamedTempFile::new_in(directory)?;
  if let Ok(metadata) = fs::metadata(path) {
    file.as_file().set_permissions(metadata.permissions())?;
  }
  file.write_all(bytes)?;
  file.as_file().sync_all()?;
  Ok(file)
}

fn install(path: &Path, replacement: Option<NamedTempFile>) -> std::io::Result<()> {
  match replacement {
    Some(file) => file.persist(path).map(|_| ()).map_err(|error| error.error),
    None => fs::remove_file(path),
  }
}
