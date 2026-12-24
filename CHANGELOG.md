# Cedar Agent changelog

This history covers stable releases and the changes since the last one. See [GitHub releases] for
tags and prereleases.

## 0.3.0 (2026-12-24)

Thanks for the requests and reports behind this version: @TheWix ([#34]), @luanya01 ([#26], [#27]),
@kevinmichaelchen ([#20]), @dtrce ([#16]), @maxprofit ([#37]) and @kai-draft ([#44]).

### Before you upgrade from 0.2.2

This version moves from Cedar 2.5 to Cedar 4.16. It refuses mistakes that 0.2.2 ignored, at the
start and in requests. Try it with your own settings, files and requests first. The Docker tag
`latest` moves to 0.3.0 with the release. The calls that OPAL makes to the agent work as before.

Start and settings:

- Flags now win over environment variables. In 0.2.2 a variable won over its flag, so `--addr` had
  no effect in the Docker image, which sets `ADDR`.
- An invalid value in a flag or a `CEDAR_AGENT_` variable stops the start. An invalid `ADDR`,
  `PORT`, `LOG_LEVEL`, `DATA`, `POLICIES` or `SCHEMA` is ignored with a warning. So is an invalid
  `AUTHENTICATION` if `--authentication` or `CEDAR_AGENT_AUTHENTICATION` sets the token. Otherwise
  it stops the start. A token that is empty or has white space around it is invalid.
- A schema, entity or policy file that is missing or invalid stops the start. 0.2.2 logged an error
  and started without the file.
- The Docker image runs as user 65532 and no longer as root, and has no shell. Make sure that this
  user can read the files you mount, and use HTTP probes.
- Log lines have the form `<time> <LEVEL> <module>: <message>`. In 0.2.2 a dash followed the module.
- The crate has one version for all platforms, `0.3.0`. Versions such as
  `0.2.2-aarch64-unknown-linux-gnu` end.

Decisions:

- `principal`, `action` and `resource` are required. Without one, the answer is HTTP 400. 0.2.2
  answered with a decision.
- With a schema, a request that does not fit it returns HTTP 400 with the reason. This covers the
  action, the principal and resource types, the context and the entities in the request. An action
  without `appliesTo` fits no request.
- The entities in one request can have at most 1,000,000 ancestors in total: each counts its
  parents, their parents and so on. More returns HTTP 400. Stored entities have no such limit.
- The schema's actions and action groups are part of every decision. A policy for an action group
  applies to all actions that the schema puts in the group, so decisions can change.
- `ip("10.0.0.1/24") == ip("10.0.0.2/24")` is false. Cedar no longer treats two ranges as equal if
  only the address differs. `isInRange` works as before.

Policies, entities and schemas:

- Policies are refused with a key that occurs twice in a record, a name that contains `__cedar`, or
  an attribute `is` that is not in quotes (`principal["is"]` works).
- A policy with an empty ID is refused.
- With a schema, a policy that can never apply is accepted, and the log has a warning with its ID.
  0.2.2 refused it.
- Entities are refused if one ID has two different definitions (0.2.2 kept the last), if the UID is
  a string or uses `__expr`, or if a value such as an IP address is invalid.
- A schema is refused if `appliesTo` leaves out `principalTypes` or `resourceTypes`, or if a name is
  declared both without a namespace and in one.
- A policy can nest about 1,000 levels. In a schema, action groups and common types that refer to
  each other can nest 200 levels.
- For all changes of the language, see the [Cedar changelog].

Answers:

- Policies and entities are returned as you sent them, with comments and formatting. 0.2.2 wrote
  them in its own form. Quotes, backslashes and control characters in policy IDs are not escaped.
- Every error is a JSON object with `reason`, `description` and `code`. HTTP 401, 413 and 422 had
  another shape, and many texts are new.
- `POST /v1/policies` returns HTTP 400 for an invalid policy, and 409 only for an ID that is taken.
- `DELETE /v1/data/` with a slash at the end returns HTTP 400. It cleared all entities before.
- A request with two `Authorization` headers returns HTTP 401.
- Answers have a `Content-Security-Policy` header. Swagger UI and RapiDoc show the agent's own API
  description.

Rust library:

- `Store` and `Snapshot` replace the traits `DataStore`, `PolicyStore` and `SchemaStore` and their
  in-memory versions.

### New

- Policy templates: the policy endpoints and `--policies` take them, and `/v1/links` and `--links`
  link them to entities. ([#26])
- `PATCH /v1/data` adds or replaces single entities. `GET` and `DELETE /v1/data/{uid}` read and
  delete one. ([#27])
- `PUT /v1/schema` takes the Cedar schema syntax as `text/plain`, and `--schema` a `.cedarschema`
  file. ([#34])
- `POST /v1/allowed_resources` lists the entities of one type that `is_authorized` allows, and
  `POST /v1/is_authorized_partial` decides a request with unknown parts. The second one is
  experimental, needs a schema and limits how deep some `if` expressions nest. ([#20])
- `--decision-authentication` sets a second token that opens only the endpoints for decisions.
  ([#16])
- The agent logs a warning when it starts without a token.
- Request bodies can have 32 MiB, up from 1 MiB. `--max-body-size` changes the limit.
- Cedar 4 adds `is`, `has` with a path such as `has a.b`, entity tags, `isEmpty`, `datetime` and
  `duration`, and enumerated entity types.
- `/v1/openapi.json` describes every endpoint, with an example for each body and the errors that the
  endpoint returns.
- Releases have a static Docker image and build attestations.

### Fixed

- Schema, policies and entities change together, one write at a time. A policy stored during a
  schema change is kept and checked against the new schema.
- If the agent runs out of stack for a policy, the answer is HTTP 500 with the ID of the policy.
- A `CEDAR_AGENT_PORT` or `PORT` that Kubernetes sets for a Service (`tcp://...`) is ignored with a
  warning.
- A start that fails prints `Error:` and the reason, with the file or the setting that is wrong.
- A decision does not copy the stored entities, so its time does not depend on their number, unless
  the request has `additional_entities`.
- Deep hierarchies in `additional_entities` take less time.
- Long work, such as a change or a decision that brings entities, runs on up to 32 threads, or two
  for each CPU if that is more. `ROCKET_MAX_BLOCKING` sets another number. Of the decisions that
  bring entities, one for each CPU runs at a time, and at least 8.
- With a schema, a change of one policy validates that policy and not all of them again, so many
  policies load faster one by one.
- Errors say what is wrong and where: the entity, attribute or policy, the field, line and column of
  the JSON, the size limit, or the `Content-Type` to send.
- Cedar, Rocket and the other dependencies are updated.

## [0.2.2](https://github.com/permitio/cedar-agent/releases/tag/0.2.2)

The Docker build moved to Rust 1.90 and Debian Bookworm and applied system security updates.

## [0.2.1](https://github.com/permitio/cedar-agent/releases/tag/0.2.1)

Updated the health-check route and response and the container publishing workflow.

## [0.2.0](https://github.com/permitio/cedar-agent/releases/tag/0.2.0)

Added a schema store and validation of policies and entities on updates.

## [0.1.4](https://github.com/permitio/cedar-agent/releases/tag/0.1.4)

Added request-scoped entities and support for `CEDAR_AGENT_` environment variables.

## [0.1.3](https://github.com/permitio/cedar-agent/releases/tag/0.1.3)

Added startup loading of policy and entity files.

## [0.1.2](https://github.com/permitio/cedar-agent/releases/tag/0.1.2)

Updated the container port and support for requests with a wildcard Accept header.

## [0.1.1](https://github.com/permitio/cedar-agent/releases/tag/0.1.1)

Updated the crate's license metadata.

## [0.1.0](https://github.com/permitio/cedar-agent/releases/tag/0.1.0)

Initial public release of the Cedar authorization server.

[#16]: https://github.com/permitio/cedar-agent/discussions/16
[#20]: https://github.com/permitio/cedar-agent/issues/20
[#26]: https://github.com/permitio/cedar-agent/issues/26
[#27]: https://github.com/permitio/cedar-agent/issues/27
[#34]: https://github.com/permitio/cedar-agent/issues/34
[#37]: https://github.com/permitio/cedar-agent/issues/37
[#44]: https://github.com/permitio/cedar-agent/issues/44
[Cedar changelog]: https://github.com/cedar-policy/cedar/blob/main/cedar-policy/CHANGELOG.md
[GitHub releases]: https://github.com/permitio/cedar-agent/releases
