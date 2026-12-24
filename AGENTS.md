# Cedar Agent development

- Use the toolchain pinned in `rust-toolchain.toml`. Run `cargo build --locked` and
  `cargo test --locked --all-features` from the project root.
- Run `cargo fmt --all -- --check` and
  `cargo clippy --locked --all-targets --all-features -- -D warnings` before committing.
  Run `cargo audit` and `cargo deny --locked check` for dependency changes.
- Follow [CONTRIBUTING.md](CONTRIBUTING.md) to install the workflow tools and Git hooks.
  Run `pnpm exec prek run --all-files` and `pnpm test`. Keep notification tests offline.
- Keep the HTTP routes, OpenAPI descriptions, README, changelog and files in `examples/` in sync.
  Run the commands of the README after a change to them or to what they show.
- If an endpoint gains or loses an error status, change `src/api_doc.rs`. The tests in
  `src/http_tests/api_doc.rs` compare the document with real answers.
- Test authorization decisions and validation failures. In particular, `entities` and
  `additional_entities` must affect only the current request.
- Take a JSON request body with `JsonBody`, not Rocket's `Json`, whose errors log the body.
  Guard an endpoint with `ApiKey`, or with `DecisionKey` if it only answers authorization
  questions.
- Read state through one `Store::snapshot` per request. Change it only through `Store::write`,
  which runs writers one at a time, and build the next state with the `Snapshot::with_` methods,
  which validate it. Run work on large input with `run_blocking`.
- `cedar-policy` is pinned with `=` because its `tpe` feature is experimental. When you raise it,
  read its changelog for `tpe` and keep `src/http_tests/partial/properties.rs` unchanged: it
  compares both partial endpoints with `is_authorized`.
- Parse text from outside only through `parsing`, which limits its nesting. If you raise a limit
  or update Cedar, measure the stack again and adjust `THREAD_STACK_SIZE`.
- Change policies, templates and links with the functions in `src/store/policy_set.rs`. They keep
  one ID space and never leave a link without a template that fits it.
- Use synthetic fixtures. Never print credentials, whole authorization headers or
  unredacted scanner reports. Report suspected exposures through [SECURITY.md](SECURITY.md).
- Pin external actions to a commit with a version comment. Give each job only the permissions
  it needs. Keep publication in the protected release job. Never publish as part of testing.
