#![deny(clippy::all)]

mod bump;
mod changelog;
mod changeset;
mod cli;
mod commands;
mod config;
mod error;
mod migration;
mod prerelease;
mod prerelease_changelog;
mod registry;
mod release;
mod transaction;
mod version_bump;
mod workspace;

use clap::Parser;
use cli::{Cli, Command, PreAction};
use error::{DeltError, Result};
use napi_derive::napi;
use std::ffi::OsString;

/// Run the same CLI for the native binary and the installed npm package.
pub fn run_with_args<I, S>(args: I) -> Result<()>
where
  I: IntoIterator<Item = S>,
  S: Into<OsString> + Clone,
{
  let command = match Cli::try_parse_from(args) {
    Ok(cli) => cli.command,
    Err(error) if !error.use_stderr() => {
      error.print()?;
      return Ok(());
    }
    Err(error) => return Err(DeltError::Cli(error.to_string())),
  };
  let cwd = std::env::current_dir()?;
  match command {
    Command::Init {
      force,
      non_interactive,
    } => commands::init(&cwd, force, non_interactive),
    Command::Migrate { dry_run } => migration::migrate(&cwd, dry_run),
    Command::New {
      bump,
      packages,
      summary,
      details,
    } => commands::new(&cwd, bump, &packages, summary, details),
    Command::Status => commands::check(&cwd, false, None),
    Command::Check { json, manifest } => commands::check(&cwd, json, manifest.as_deref()),
    Command::Bump {
      package,
      group,
      dry_run,
    } => commands::bump(&cwd, package, group, dry_run),
    Command::Release { manifest, dry_run } => commands::release(&cwd, manifest.as_deref(), dry_run),
    Command::Pre { action } => match action {
      PreAction::Enter {
        name,
        tag,
        packages,
      } => commands::pre(&cwd, &packages, name.or(tag)),
      PreAction::Exit { packages } => commands::pre(&cwd, &packages, None),
      PreAction::Status => commands::pre_status(&cwd),
    },
  }
}

#[napi]
pub fn run_cli(args: Vec<String>) -> napi::Result<()> {
  run_with_args(std::iter::once("delt".to_owned()).chain(args))
    .map_err(|error| napi::Error::from_reason(error.to_string()))
}
