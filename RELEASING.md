# Releasing

Releases are intentionally prepared in a pull request, rather than published from every feature branch.

## Flow

1. Add Delt release files with `delt new` in feature branches.
2. Merge those changes into `main`.
3. The `Release` workflow runs `delt bump` on the `delt-release` branch and creates or updates a version pull request.
4. Review and merge the version pull request, including versions, changelogs, and `.delt/releaseplan.txt`.
5. The next `main` push runs the configured native build and `delt release` for the committed versions.

## GitHub setup

- Add `NPM_TOKEN` as a repository secret. The workflow also needs `GITHUB_TOKEN` permissions for `contents: write` and `pull-requests: write`.
- Configure the package version and changelog in the bump PR before promoting it.

The release workflow uses the local Delt GitHub Action. It reads `.delt/releaseplan.txt`, publishes the committed package versions, skips versions already present on npm, and removes the plan in the CI workspace after a successful release.
