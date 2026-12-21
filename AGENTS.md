# Cedar Agent development

- Use the toolchain pinned in `rust-toolchain.toml`. Run `cargo build --locked` and
  `cargo test --locked --all-features` from the project root.
- Run `cargo fmt --all -- --check` and
  `cargo clippy --locked --all-targets --all-features -- -D warnings` before committing.
  Run `cargo audit` and `cargo deny --locked check` for dependency changes.
- Follow [CONTRIBUTING.md](CONTRIBUTING.md) to install the workflow tools and Git hooks.
  Run `.github/scripts/node_modules/.bin/prek run --all-files` and
  `pnpm --dir .github/scripts test`. Keep notification tests offline.
- Keep the HTTP routes, OpenAPI descriptions and example JSON in sync. Test authorization
  decisions and validation failures. In particular, `entities` and `additional_entities`
  must affect only the current request.
- Use synthetic fixtures. Never print credentials, whole authorization headers or
  unredacted scanner reports. Report suspected exposures through [SECURITY.md](SECURITY.md).
- Pin external actions to a commit with a version comment. Give each job only the permissions
  it needs. Keep publication in the protected release job. Never publish as part of testing.
