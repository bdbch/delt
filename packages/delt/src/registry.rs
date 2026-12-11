use crate::error::{DeltError, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Output};

pub fn package_manager(name: &str) -> Command {
  #[cfg(windows)]
  let command = Command::new(format!("{name}.cmd"));
  #[cfg(not(windows))]
  let command = Command::new(name);
  command
}

#[derive(Default)]
pub struct Registry {
  available: HashMap<(String, String, String, Option<String>), bool>,
}

impl Registry {
  /// Resolve an npm range in the same registry used for publishing this package.
  pub fn contains(
    &mut self,
    cwd: &Path,
    name: &str,
    range: &str,
    registry: Option<&str>,
  ) -> Result<bool> {
    let key = (
      cwd.display().to_string(),
      name.into(),
      range.into(),
      registry.map(str::to_owned),
    );
    if let Some(available) = self.available.get(&key) {
      return Ok(*available);
    }
    let mut command = package_manager("npm");
    command.current_dir(cwd).args([
      "view",
      &format!("{name}@{range}"),
      "version",
      "--json",
      "--prefer-online",
    ]);
    if let Some(registry) = registry {
      command.args(["--registry", registry]);
    }
    let output = command.output().map_err(|error| {
      DeltError::Other(format!("Could not check {name}@{range} in npm: {error}"))
    })?;
    let json: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
    let missing = json.pointer("/error/code").and_then(Value::as_str) == Some("E404");
    let available = if output.status.success() {
      match json {
        Value::String(version) => !version.is_empty(),
        Value::Array(versions) => versions.iter().any(Value::is_string),
        Value::Null if output.stdout.iter().all(u8::is_ascii_whitespace) => false,
        _ => {
          return Err(command_error(
            &format!("npm view {name}@{range} returned invalid JSON"),
            &output,
          ));
        }
      }
    } else if missing {
      false
    } else {
      return Err(command_error(
        &format!("Could not check {name}@{range} in npm"),
        &output,
      ));
    };
    self.available.insert(key, available);
    Ok(available)
  }
}

pub fn command_error(operation: &str, output: &Output) -> DeltError {
  let stderr = String::from_utf8_lossy(&output.stderr);
  let stdout = String::from_utf8_lossy(&output.stdout);
  DeltError::Other(
    format!(
      "{operation} ({}). {} {}",
      output.status,
      stderr.trim(),
      stdout.trim()
    )
    .trim_end()
    .to_owned(),
  )
}
