# Releasing

Releases are prepared in scoped pull requests rather than published from feature branches.

## Flow

1. Add changesets to `.delt/changesets/` with `delt new` in feature branches (per-package settings such as `preRelease` live in `packages/<pkg>/.delt/package-config.json`).
2. Merge those changes into `main`.
3. The `Release` workflow runs `delt bump` per active target and creates or updates a version pull request containing the version bumps, changelogs, and an immutable manifest under `.delt/releases/`.
4. Review and merge the version pull request.
5. The next `main` push runs the configured native build and `delt release --manifest <path>` for the merged manifest.

## GitHub setup

- Add `NPM_TOKEN` as a repository secret. The workflow also needs `GITHUB_TOKEN` permissions for `contents: write` and `pull-requests: write`.
- Configure the package version and changelog in the bump PR before promoting it.

The release workflow uses the local Delt GitHub Action. It reads the manifest introduced by the merged release PR, publishes the committed package versions, and skips versions already present on npm.
