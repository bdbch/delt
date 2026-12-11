# Delt

Versioning, changelogs, and npm releases for packages and package groups.

```bash
npm install --save-dev @bdbchgg/delt
npx delt init
```

Read the [documentation](https://delt.dev) for usage and the [GitHub Action setup](ACTION.md) for CI.

## Development

```bash
cargo build && cargo test --workspace
node --test action/release.test.js
```

## Vibecode disclaimer

This project was built with help from AI agents. I review every change and use TDD to keep features from breaking. Feedback and pull requests from the Rust community are welcome.
