# Delt GitHub Action

The Action opens one release pull request per active package or named group. A release PR updates versions and changelogs, consumes the target's changesets, and adds a manifest under `.delt/releases/`. After merge, the Action checks out the merge commit and publishes the package versions in that manifest.

```yaml
name: Release
on:
  push:
    branches: [main]
  workflow_dispatch:
  pull_request_target:
    branches: [main]

permissions:
  contents: write
  pull-requests: write
  statuses: write

jobs:
  check-regular-pr:
    if: github.event_name == 'pull_request_target'
    runs-on: ubuntu-latest
    permissions:
      pull-requests: read
      statuses: write
    steps:
      - uses: bdbch/delt@v2

  release:
    if: github.event_name != 'pull_request_target'
    runs-on: ubuntu-latest
    concurrency:
      group: delt-release-main
      cancel-in-progress: false
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - uses: pnpm/action-setup@v4
      - uses: actions/setup-node@v4
        with:
          node-version: 24
      - run: pnpm install --frozen-lockfile
      - uses: bdbch/delt@v2
        env:
          NPM_TOKEN: ${{ secrets.NPM_TOKEN }}
```

In the base branch rules, require **Delt / release plan** and enable **Require branches to be up to date before merging**. The release job posts the status on generated release PRs. The `pull_request_target` job posts the same status on regular PRs and checks that they leave release manifests intact. Keep this job separate from builds and publish jobs. Enable pull request creation for GitHub Actions or pass a GitHub App token with the workflow permissions above. Use one concurrency group for every workflow that runs Delt against the same base branch.

| Input | Default | Purpose |
| --- | --- | --- |
| `github-token` | Workflow token | Push release branches and set pull request statuses. |
| `cwd` | `.` | Workspace root containing `.delt/config.json`. |
| `base-branch` | Configured `baseBranch` | Branch receiving release pull requests. |
| `branch` | `delt-release` | Prefix for stable release branches. |
| `check` | `pnpm exec delt check --json` | List targets and check a prepared manifest. |
| `version` | `pnpm exec delt bump` | Prepare the target passed by the Action. |
| `release` | `pnpm exec delt release` | Publish the manifest passed by the Action. |
| `pre-publish` | | Optional build command run from the merged checkout. The manifest path is in `DELT_MANIFEST`. |
| `lockfile` | Detected from the workspace | Override the command that regenerates lockfiles for a release PR. |
| `commit-message` | `chore: release` | Message for generated release commits. |
| `pr-title` | `chore: release` | Title prefix. |
| `setup-git-user` | `true` | Set the Git author to the Actions bot. |

`pull-request-numbers` and `manifest-ids` are JSON arrays. `published` is true if the run completed at least one manifest. `has-release` is true when the run found an active target or an unfinished merged manifest.

After a failure, run the workflow again. Delt reads unfinished manifests in base branch history, skips versions already on npm, and waits for older releases of the same package before publishing a newer one. Keep the `delt-published/*` tags. They record completed manifests.
