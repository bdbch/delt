# Delt

Delt prepares versions, changelogs, and npm releases for individual packages and named groups.

## Quick start

```bash
npm install --save-dev @bdbchgg/delt
npx delt init
npx delt new -p @scope/core:patch --summary "Fix transaction mapping"
npx delt status
npx delt bump --package @scope/core --dry-run
npx delt bump --package @scope/core
npx delt release
```

Use `--group <name>` to prepare a fixed or linked group. If several releases are prepared, pass `--manifest <path>` to publish a specific release.

For an existing Delt v1 project, run `npx delt migrate --dry-run` to preview the conversion and `npx delt migrate` to apply it.

## Commands

| Command | Purpose |
| --- | --- |
| `delt init` | Create the root configuration. |
| `delt new` | Create a changeset for each selected package. |
| `delt status` | Show pending release targets, versions, and blockers. |
| `delt check --json` | List targets and prepared manifests for automation. |
| `delt bump` | Prepare one package or group release. |
| `delt release` | Publish the approved versions in a manifest. |
| `delt pre` | Set, clear, or inspect a package's pre-release tag. |
| `delt migrate` | Convert a v1 workspace to v2. |

See the [documentation](https://delt.dev) and [GitHub Action setup](ACTION.md).

## Build

Run `cargo build --release` for the standalone CLI or `pnpm build` for the native Node.js package. Run `cargo test --workspace` for Rust tests and `cargo build && node --test action/release.test.js` for the CLI and Action fixtures.

## Vibecode Disclaimer

This project was vibecoded. I'm still learning Rust, and I use AI agents to review code, explain patterns, and help me understand what's going on. That said, I don't just blindly trust the output: I read through every change, I understand (most of) what the code does, and I make deliberate decisions. I also enforce TDD to make sure existing features don't break as the project evolves.

I'd love to get some eyes from the Rust community on best practices, patterns, and anything that could be improved. Pull requests, issues, and feedback are very welcome.
