# Contributing to Cedar Agent

Try the [example](README.md#try-it) first, and read the [code of conduct](CODE_OF_CONDUCT.md).
Report vulnerabilities [privately](SECURITY.md), not in an issue or a pull request.

## Set up a checkout

Install rustup. The [toolchain file](rust-toolchain.toml) selects the version of Rust, rustfmt and
Clippy. Cargo is all you need to build, run and test the agent. The checks of the workflows and the
Git hooks also need Node.js 26.15.0 and pnpm 12.29.0, as pinned in [package.json](package.json), and
Git, Bash, curl and jq. Run all commands from the root of the repository. The workflow tests make no
network calls.

```sh
cargo fetch --locked
cargo build --locked
pnpm audit --audit-level=moderate
pnpm install --frozen-lockfile --ignore-scripts
pnpm exec prek install
```

The first run of the hooks downloads pinned tools. They check spelling, secrets, workflows, shell
scripts, Rust and TypeScript.

## Test a change

Use `cargo fmt --all` to format the Rust code. No test needs credentials or calls a service.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
pnpm test
pnpm exec prek run --all-files
```

For a change of dependencies, commit the lockfile with the manifest. Keep installation scripts
disabled and the delay of seven days for new versions of the workflow tools. Install cargo-audit and
cargo-deny in the versions of [install-tools.sh](.github/scripts/install-tools.sh), which itself is
made for the CI runners, and run:

```sh
cargo audit
cargo deny --locked check
```

- For a change of the HTTP API, add a test that sends the request and checks the answer. These tests
  are in `src/http_tests/`, and those of the library in `tests/`. Update the descriptions in the
  code, which become the OpenAPI document, the [README](README.md) and the files in `examples/`.
- Add a line to the [changelog](CHANGELOG.md) for each change that a user can notice. If a user must
  act before the upgrade, put it into that section.
- For a change of a workflow, test missing inputs and failed jobs. Never use a live webhook in a
  test.

Open a pull request against `main`. Say what changes for users, which issue it addresses and which
checks you ran. The `CI` check needs the tests, builds and scans to pass. The scheduled
[Security workflow](.github/workflows/security.yml) checks the dependencies, the Git history and the
published `latest` and stable images on both platforms twice a week.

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
`cedar-agent` crate on crates.io to trust `permitio/cedar-agent`, workflow `build_release.yml` and
environment `release`. Scope the Docker Hub OIDC connection to that environment and the
`permitio/cedar-agent` image. Set the repository variables `DOCKERHUB_ORGANIZATION` and
`DOCKERHUB_OIDC_CONNECTIONID`. Registry access uses short-lived credentials.

The current workflow attaches Linux archives after the GitHub release is published. Immutable
releases must stay disabled until the workflow can upload these assets to a draft first.

1. Set the version in `Cargo.toml`, `Cargo.lock` and the changelog in the pull request that you
   release. Publish the merged commit once its `CI` passed. The tag must match the version
   committed in `Cargo.toml`, with an optional leading `v`. For prereleases, use an `alpha.N`,
   `beta.N` or `rc.N` suffix after a hyphen and set the GitHub prerelease flag.
2. The workflow builds a portable crate and GNU/Linux archives for x86-64 and ARM64. The
   two-platform image uses separate static musl binaries with an embedded Cargo dependency
   inventory. The workflow checks the candidate and verifies digests before publication.
3. After environment approval, the workflow publishes the crate to crates.io, attaches the binaries
   to GitHub and pushes the image tag to Docker Hub. Only the latest stable release advances
   `latest`. Verification downloads the artifacts and checks provenance and inventories.
4. If publishing stops midway, inspect all three destinations and compare checksums before retrying.
   Keep existing artifacts and never reuse a version for different content.
