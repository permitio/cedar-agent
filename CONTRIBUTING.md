# Contributing to Cedar Agent

Start with the [local example](README.md#try-an-authorization-check) and the
[code of conduct](CODE_OF_CONDUCT.md). Send security reports through the
[private reporting process](SECURITY.md).

## Set up a checkout

Install rustup. The [toolchain file](rust-toolchain.toml) selects Rust, rustfmt and Clippy.
The application builds and runs with Cargo. For the GitHub Actions checks, use Node.js 26.15.0
and pnpm 12.29.0 as pinned in [package.json](package.json). Run pnpm from the repository root.
The workflow tests also use Bash and jq. They make no network calls.

```sh
cargo fetch --locked
cargo build --locked
pnpm audit --audit-level=moderate
pnpm install --frozen-lockfile --ignore-scripts
pnpm exec prek install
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
pnpm test
pnpm exec prek run --all-files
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
jobs. Never use live webhooks in tests.

Open a pull request against `main`. Include the user-visible change, the issue it addresses and
the checks you ran. The `CI` check combines the test, build and security jobs. The scheduled
[Security workflow](.github/workflows/security.yml) checks dependencies, Git history and both
platforms of the published `latest` and stable release images twice a week.

### Slack messages

The [`slack-notify`](https://github.com/permitio/actions/tree/main/slack-notify) action words
and posts the Slack messages of three workflows:

- `security.yml` posts the findings of its scans and what could not be scanned. When there is
  nothing to report, it posts nothing.
- `build_release.yml` posts each release, or that a release failed.
- `ci.yml` posts that `CI` did not pass on `main`.

To change a message, edit the `config` of its step. The README of the action lists the keys.
With `dry-run: true` on the step the action posts nothing, sets the message as its output
`payload`, and fails if the configuration is wrong. The run logs of this repository are public,
so do not print the message of the security scan.

The last step of each of these jobs posts a short text when the action did not start. Keep its
script the same in every workflow. `slack-steps.test.ts` compares them and checks each `config`.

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
