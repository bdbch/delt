use crate::changeset::BumpType;
use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "Version and publish workspace packages")]
pub struct Cli {
  #[command(subcommand)]
  pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
  /// Create the workspace release configuration.
  Init {
    #[arg(long)]
    force: bool,
    #[arg(long)]
    non_interactive: bool,
  },
  /// Create changesets for one or more packages.
  New {
    bump: Option<BumpType>,
    #[arg(short, long = "package")]
    packages: Vec<String>,
    #[arg(long)]
    summary: Option<String>,
    #[arg(long)]
    details: Option<String>,
  },
  /// Show pending targets, versions, and blockers.
  Status,
  /// Show release targets and prepared manifests for automation.
  Check {
    #[arg(long)]
    json: bool,
    #[arg(long)]
    manifest: Option<PathBuf>,
  },
  /// Prepare one package or group release.
  Bump {
    #[arg(long, conflicts_with = "group")]
    package: Option<String>,
    #[arg(long)]
    group: Option<String>,
    #[arg(long)]
    dry_run: bool,
  },
  /// Publish the versions in a prepared manifest.
  Release {
    #[arg(long)]
    manifest: Option<PathBuf>,
    #[arg(long)]
    dry_run: bool,
  },
  /// Manage package pre-release settings.
  Pre {
    #[command(subcommand)]
    action: PreAction,
  },
  /// Convert an existing Delt configuration and changesets to v2.
  Migrate {
    #[arg(long)]
    dry_run: bool,
  },
}

#[derive(Subcommand)]
pub enum PreAction {
  /// Set or change a package's pre-release tag.
  Enter {
    #[arg(required_unless_present = "tag", conflicts_with = "tag")]
    name: Option<String>,
    #[arg(long)]
    tag: Option<String>,
    #[arg(short, long = "package")]
    packages: Vec<String>,
  },
  /// Schedule promotion to a stable version.
  Exit {
    #[arg(short, long = "package")]
    packages: Vec<String>,
  },
  /// Show configured pre-release tags.
  Status,
}
