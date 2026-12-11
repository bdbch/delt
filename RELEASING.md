# Releasing Delt

1. Run `cargo run --bin delt -- new -p @bdbchgg/delt:patch --summary "Describe the change"` and commit the changeset in `.delt/changesets/` with the feature. Per-package settings such as `preRelease` live in `packages/<pkg>/.delt/package-config.json`.
2. Merge the feature into `main`. The Release workflow prepares or updates the release PR for `@bdbchgg/delt`.
3. Review the versions, changelog, lockfiles, consumed changesets, and manifest in the release PR. Merge when **Delt / release plan** passes on the current base.
4. The next workflow run builds the native packages at the merged commit and publishes the approved version. If publishing fails, run the workflow again. Delt skips versions that already exist.

The workflow needs `NPM_TOKEN` and GitHub permissions for contents, pull requests, and commit statuses. See [Action setup](ACTION.md) for the branch rules.
