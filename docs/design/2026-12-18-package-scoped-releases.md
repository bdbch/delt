# Package-scoped release plan

## Goal

Delt should let maintainers version, review, and publish one package or one group at a time. A workspace can release a stable group while an unrelated package stays in beta. Merging one release PR publishes only the versions approved in that PR.

Delt already discovers workspaces, supports `fixed` and `linked` groups, tracks pre-release mode per package, and publishes from a prepared release plan. Today, changesets live centrally, `delt bump` prepares one plan, and the GitHub Action opens one release PR. The new workflow keeps the existing commands and gives each release its own scope.

## Configuration and files

The root config defines which workspace packages Delt manages, which groups they belong to, and repo-wide defaults. `packages` is optional and selects from discovered workspace packages using root-relative paths or globs. Omit it to manage all discovered packages. `configVersion` explicitly opts into the new layout so existing repos can keep using their current files until they migrate.

### Monorepo

`.delt/config.json`

```json
{
  "configVersion": 2,
  "baseBranch": "main",
  "packages": ["packages/*"],
  "fixed": {
    "core": ["@acme/a", "@acme/b", "@acme/c"]
  },
  "linked": {
    "tools": ["@acme/d", "@acme/e"],
    "ui": ["@acme/g", "@acme/h"]
  }
}
```

`packages/f/.delt/package-config.json`

```json
{
  "preRelease": "beta"
}
```

```text
repo/
├── package.json
├── pnpm-workspace.yaml
├── .delt/config.json
└── packages/
    ├── a/
    │   ├── package.json
    │   └── .delt/changesets/add-export.md
    ├── b/package.json
    ├── c/package.json
    ├── d/
    │   ├── package.json
    │   └── .delt/changesets/fix-timeout.md
    ├── e/package.json
    ├── f/
    │   ├── package.json
    │   └── .delt/
    │       ├── package-config.json
    │       └── changesets/add-preview.md
    ├── g/
    │   ├── package.json
    │   └── .delt/changesets/fix-focus.md
    └── h/package.json
```

Package configs are optional. `preRelease` is the package setting needed for the initial rollout. Keep npm registry and access overrides in `publishConfig` in `package.json`.

### Single-package project

The package lives at the repo root, so its settings go under `package` in the root config.

`.delt/config.json`

```json
{
  "configVersion": 2,
  "baseBranch": "main",
  "package": {
    "preRelease": "beta"
  }
}
```

```text
repo/
├── package.json
└── .delt/
    ├── config.json
    └── changesets/add-preview.md
```

### Changeset format

The containing package owns the changeset. The filename can describe the change. The frontmatter contains one required field, `bump`, with `patch`, `minor`, or `major`. The Markdown body supplies the changelog text.

```markdown
---
bump: minor
---

Add preview support.
```

A change that affects several packages can create one file per package in a single `delt new` invocation. Each file can carry its own bump. The planner uses the highest pending bump for each package and includes each changeset's text in that package's changelog.

## Release planning

- **Fixed groups** share a target version. A pending change in any member schedules all members. For a stable bump, apply the highest requested bump to the highest current version in the group.
- **Linked groups** share the highest requested bump level. Each package computes its target from its own version and pre-release mode.
- **Ungrouped packages** release independently. Each package with pending work gets its own plan.

Group names provide stable identifiers for PR branches. Resolve package-name globs and exclusions before validating membership. Report unknown explicit package names, duplicate group names, and overlapping memberships before preparing a release.

The planner returns one entry per active group or ungrouped package. Each entry identifies the target, version changes, consumed changesets, dependency updates, and blockers. Applying one entry updates only its packages and consumes only its changesets. Workspace-level generated files such as a lockfile may also change.

### Pre-releases

The package config records the requested tag. Read the current base version and counter from the package version. Entering beta from `1.2.3` with a pending minor bump produces `1.3.0-beta.1`. Later releases on that tag increment the counter. Changing the tag on an active pre-release starts the new tag at counter 1 on the same base. Retain the current base-version behavior for an active pre-release series.

`delt pre exit` clears the configured tag. A pre-release version paired with stable config schedules promotion to its stable base, even with no pending changeset. If changesets are pending too, apply their highest bump to that stable base and consume them in the same release. For example, exiting `1.3.0-beta.2` with a pending minor changeset produces `1.4.0`. Fixed-group members enter, change tags, and exit together. Linked-group members can use different tags.

Publish pre-releases under their pre-release tag and stable versions under `latest` by default. Keep the resolved tag in the release manifest.

### Internal dependencies

Keep dependency updates with the package that declares the dependency. If preparing `core` requires an `ui` package to change its dependency range and ship it, schedule that change in the `ui` release with an explicit reason in `delt status`. Apply the configured dependency update policy, and check the dependency ranges that will appear in the published package, including transformed `workspace:` ranges.

When a release requires a version from another group that is unavailable in the registry, show the prerequisite in `status` and block the dependent PR's merge check. A compatible version already available in the registry allows the dependent release to proceed. Report cycles that require unpublished versions across groups so maintainers can adjust the dependency ranges or group membership.

## CLI

```sh
delt init
delt new
delt new patch
delt new -p @acme/a:minor -p @acme/f:patch --summary "Add preview support"
delt status

delt pre enter beta --package @acme/f
delt pre exit --package @acme/f

delt bump --group core --dry-run
delt bump --package @acme/f
delt release --manifest <path>
```

- `init` sets up the root config. `new` prompts for packages, bumps, and changelog text. Inside a package, use that package by default. In a single-package project, skip package selection. Explicit package and summary arguments support scripts.
- `status` shows pending targets, versions, and blockers. `check --json` exposes the same release targets and manifest information to CI.
- `pre` uses the current package when one is clear. From a workspace root, use `--package` or the interactive picker. Continue accepting the existing `pre enter --tag beta` form.
- `bump` takes the only pending target or prompts when several are pending. CI passes `--group` or `--package` explicitly. A grouped package belongs to its group's release, so `--package` for that package points the caller to `--group`. A dry run performs no writes.
- `release` takes a manifest path or uses the only prepared manifest. If several are available, require an explicit path. Keep the existing dry-run option.

## GitHub Action

With changes in A, D, F, and G, the Action manages four release PRs:

| Target | Packages | Versioning |
| --- | --- | --- |
| `core` | A, B, C | Same target version |
| `tools` | D, E | Same bump level |
| `@acme/f` | F | Independent beta |
| `ui` | G, H | Same bump level |

1. Plan from the latest base branch. Create or update one PR per active target on a stable branch. Record the base commit and reject stale plans before merge. Recompute the remaining plans and regenerate shared lockfiles after a merge. Serialize branch updates so older workflow runs cannot overwrite fresher plans.
2. Commit an immutable manifest at a unique path for each prepared release. Record the target, package names, paths, exact versions, and resolved npm tags. The PR contains its version changes, changelogs, consumed changesets, and any generated files needed to build that release.
3. After merge, identify the manifest introduced by that PR and check out the merged commit. Validate that the package metadata matches the manifest. Publish only listed versions and keep the existing handling for private packages. Pending changesets for other targets do not delay this publish.
4. On retry, check the exact package version in the registry and resume with the missing entries. Publishing a group can partially succeed, so retain the manifest and report which entries remain. Keep merged releases queued by manifest ID so close merges cannot overwrite or cancel each other's publish jobs. Process newer manifests for the same package after older ones so retries cannot move npm tags backwards.

Merging F's PR publishes only F under `beta`. The other three PRs remain available for independent review and merge, subject to their dependency checks.

## Implementation plan

Each step is a separate review unit. Keep the legacy workflow working while building and verifying the new one.

| Step | Work | Acceptance check |
| --- | --- | --- |
| 1. Config and local changesets | Add v2 config loading, package ownership, frontmatter parsing, and local file creation. Resolve the workspace root before loading package configs. Wire `init`, `new`, and discovery to the new layout. | `new` writes the right files from the root, a package directory, and a single-package project. Invalid configs and frontmatter identify the affected file. Legacy discovery still works. |
| 2. Package pre-release mode | Wire `pre enter`, `pre exit`, and `pre status` to package configs and version-derived counters. Calculate group membership before assigning pre-release versions. | Cover first beta, next beta, tag change, promotion without a changeset, fixed-group consistency, and mixed linked-group tags. |
| 3. Scoped planning and apply | Split the release planner by target. Add selectors, dependency propagation and blockers, scoped writes, and machine-readable output. Preflight each plan before writing and consume its changesets only after preparing the release. | An eight-package fixture produces four plans. Applying F touches only F's release data. A cross-group dependency creates an ordered plan and a cycle yields a clear diagnostic. |
| 4. Manifest-based publish | Write distinct versioned manifests and teach `release` to consume an explicit manifest. Verify the manifest against package metadata before publishing. | Prepare two releases in one checkout and dry-run either independently. Simulate a partial publish and verify that retry publishes only the missing version. |
| 5. Migration and CLI docs | Provide an opt-in migration with a preview. Convert named group definitions, split central changesets without changing text or bump levels, and move pre-release mode into package configs. Refuse to migrate a prepared legacy release until it is published or discarded. Validate that counters can be preserved from the checked-in versions before replacing old state. | Migrate a legacy fixture with a multi-package changeset and active beta. The first v2 plan matches the expected package bumps and continues the beta sequence. |
| 6. GitHub Action | Reuse the CLI planner to reconcile release PRs, run dependency checks, and publish merged manifests. Keep the single-PR Action workflow for legacy configs. | Exercise four concurrent PRs, a dependency-blocked PR, a partial publish retry, and two quick merges. Verify the installed CLI and Action in a fixture repository before rollout. |

The local workflow ships after steps 1 through 5. The GitHub Action follows once scoped planning, migration, and publishing work without CI.
