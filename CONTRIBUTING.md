# Contributing to Cedar Agent

Start with the [local example](README.md#try-an-authorization-check) and the
[code of conduct](CODE_OF_CONDUCT.md). Send security reports through the
[private reporting process](SECURITY.md).

## Set up a checkout

Install rustup. The [toolchain file](rust-toolchain.toml) selects Rust, rustfmt and Clippy.
The application builds and runs with Cargo. For the GitHub Actions checks, use Node.js 24.24.0
and pnpm 12.29.0 as pinned in [.github/scripts/package.json](.github/scripts/package.json).
The notification tests also use Git, Bash, curl and jq. They intercept network calls locally.

```sh
cargo fetch --locked
cargo build --locked
pnpm --dir .github/scripts audit --audit-level=moderate
pnpm --dir .github/scripts install --frozen-lockfile --ignore-scripts
.github/scripts/node_modules/.bin/prek install
```

The first hook run downloads pinned tools. The pre-commit configuration includes spell checking,
secret scanning, workflow checks, shell linting, Rust checks and TypeScript checks. If you change
a dependency, commit the lockfile with the manifest. Retain the seven-day delay on new workflow
tool versions and keep installation scripts disabled.

## Test a change

Run commands from the repository root. Use `cargo fmt --all` to apply Rust formatting.
The Rust tests use local fixtures. They need no service credentials.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
pnpm --dir .github/scripts test
.github/scripts/node_modules/.bin/prek run --all-files
```

To reproduce the dependency gates, install cargo-audit and cargo-deny using the versions in
[install-tools.sh](.github/scripts/install-tools.sh). The installer itself targets the Linux
x86-64 runner.

```sh
cargo audit
cargo deny --locked check
```

For an API change, add a request and an expected response to the tests. Update examples and
OpenAPI field descriptions together. For a workflow change, test missing inputs and failed
jobs. Preview the notifications offline with `node .github/scripts/slack-previews.ts`.
Generated payloads stay out of Git. Never use live webhooks in tests.

Open a pull request against `main`. Include the user-visible change, the issue it addresses and
the checks you ran. The `CI` check combines the test, build and security jobs. The scheduled
[Security workflow](.github/workflows/security.yml) checks dependencies, Git history and both
platforms of the published `latest` and stable release images twice a week.

## How maintainers publish

Merging a change does not publish anything. Publishing a GitHub release triggers
[build_release.yml](.github/workflows/build_release.yml). Only maintainers should initiate it.

Before enabling publication, configure the protected `release` environment. Authorize the
`cedar-agent` crate on crates.io to trust `permitio/cedar-agent`, workflow `build_release.yml`
and environment `release`. Scope the Docker Hub OIDC connection to that environment and the
`permitio/cedar-agent` image. Set the repository variables `DOCKERHUB_ORGANIZATION` and
`DOCKERHUB_OIDC_CONNECTIONID`. Registry access uses short-lived credentials.

The current workflow attaches Linux archives after the GitHub release is published. Immutable
releases must stay disabled until the workflow can upload these assets to a draft first.

1. Use a merged commit with passing `CI`. The tag must match the version committed in
   `Cargo.toml`, with an optional leading `v`. For prereleases, use an `alpha.N`, `beta.N` or
   `rc.N` suffix after a hyphen and set the GitHub prerelease flag.
2. The workflow builds a portable crate and GNU/Linux archives for x86-64 and ARM64.
   The two-platform image uses separate static musl binaries with an embedded Cargo dependency
   inventory. The workflow checks the candidate and verifies digests before publication.
3. After environment approval, the workflow publishes the crate to crates.io, attaches the
   binaries to GitHub and pushes the image tag to Docker Hub. Only the latest stable release
   advances `latest`. Verification downloads the artifacts and checks provenance and inventories.
4. If publishing stops midway, inspect all three destinations and compare checksums before
   retrying. Keep existing artifacts and never reuse a version for different content.
