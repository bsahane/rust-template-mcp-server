# CI/CD

| Workflow | Runs on | Does |
|---|---|---|
| Tests | Push to main, pull requests | All tests with PostgreSQL on stable Rust and 1.94, 80% coverage, dependency audit, image build, start and scan |
| Pre-commit | Push to main, pull requests | Formatting, Clippy, file checks, secret scan of the whole history |
| Release | Tags `v*` | Builds for amd64 and arm64, scans, signs, and publishes to GHCR with provenance and an SBOM |
| Stale | Weekly | Closes inactive issues and pull requests |
| Dependabot | Weekly | Updates crates, actions and base images |

Actions are pinned to commits, so a moved tag cannot change what runs.

## Run the checks locally

```bash
make lint test-all audit pre-commit
```

`make audit` needs [cargo-deny](https://embarkstudios.github.io/cargo-deny/), and `make coverage` needs [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov).

## Release

1. Set `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, and add the changes to `CHANGELOG.md`.
2. Merge, then push the matching tag, for example `v0.2.0`. The workflow stops if the tag and version differ.

Check a published image. Its name is the repository in lowercase; the identity keeps the original spelling:

```bash
cosign verify ghcr.io/owner/repo:v0.2.0 \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  --certificate-identity-regexp '^https://github.com/OWNER/REPO/'
```

## Repository settings

Require the workflows and a review before merging to `main`. Turn on Secret Scanning and Push Protection.
