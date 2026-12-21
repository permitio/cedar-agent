# Cedar Agent

Cedar Agent answers authorization questions over HTTP. Load [Cedar] policies, entities and an
optional schema, then ask whether a principal can perform an action on a resource. Each server
keeps its own state in memory.

[CI] · [Releases] · [Docker Hub] · [crates.io] · [Contributing](CONTRIBUTING.md) ·
[Security](SECURITY.md) · [Apache 2.0](LICENSE)

## Try an authorization check

Install [rustup] and curl. Clone the repository to get the example files and the pinned Rust
toolchain. These commands run the code in your checkout.

```sh
git clone https://github.com/permitio/cedar-agent.git
cd cedar-agent
cargo build --locked
cargo test --locked --all-features
cargo run --locked -- --addr 127.0.0.1 \
  --schema examples/schema.json \
  --data examples/data.json \
  --policies examples/policies.json
```

In a second terminal in the repository, check whether an administrator can create the example
document. The [request](examples/allowed_authorization_query.json) supplies the three Cedar IDs.

```sh
base=http://127.0.0.1:8180
curl -fsS "$base/health"
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary @examples/allowed_authorization_query.json
```

```json
{
  "decision": "Allow",
  "diagnostics": { "reason": ["admins-policy"], "errors": [] }
}
```

Repeat with a viewer. The [policies](examples/policies.json) grant viewers read and list
access only, so the create request returns `Deny`. Both decisions use HTTP 200. Your application
must check `decision` before granting access.

```sh
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary @examples/denied_authorization_query.json
```

Explore the running API in [Swagger UI] or [RapiDoc], or download the [OpenAPI JSON].

### Run the same example in Docker

Stop the local server first. Build the image from this checkout and mount the examples read-only.

```sh
docker build -t cedar-agent:local .
docker run --rm -p 127.0.0.1:8180:8180 \
  --mount "type=bind,src=$PWD/examples,dst=/examples,readonly" \
  cedar-agent:local --schema /examples/schema.json \
  --data /examples/data.json --policies /examples/policies.json
```

The image runs a static Linux binary as a non-root user in a scratch container. It includes no
shell. Make sure the container user can read the mounted files.

## Supply entities for one request

`POST /v1/is_authorized` requires `principal`, `action` and `resource` as Cedar ID strings.
Use `context` for optional request facts. Each request evaluates a single resource. The API
does not offer partial evaluation or enumerate permitted resources.

Supply entity data only from trusted sources. A caller who controls group membership could
grant themselves access.

| Request fields | Entities used for this decision |
| --- | --- |
| Neither field | The stored [entities](examples/data.json) |
| `entities` | Only the supplied array. An empty array selects no entities. |
| `additional_entities` | Stored entities plus the supplied array |
| Both | `entities` plus `additional_entities` |

Neither field writes to the store. Conflicting definitions of one entity ID return HTTP 400.
The [temporary user example](examples/additional_entities.json) adds a user to the admin role
for just one decision.

```sh
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary @examples/additional_entities.json
```

This returns `Allow`. Send the same query without `additional_entities` and the temporary user
has no role, so the answer is `Deny`.

```sh
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary '{
    "principal": "User::\"temporary\"",
    "action": "Action::\"create\"",
    "resource": "Document::\"cedar-agent.pdf\""
  }'
```

## Manage the in-memory stores

| Endpoint | Methods | Purpose |
| --- | --- | --- |
| `/v1/data` | GET, PUT, DELETE | Read, replace or clear the entire entity list |
| `/v1/policies` | GET, PUT, POST | Read or replace the policy list, or create one policy |
| `/v1/policies/{id}` | GET, PUT, DELETE | Read, update or delete a policy |
| `/v1/schema` | GET, PUT, DELETE | Read, replace or clear the [JSON schema](examples/schema.json) |
| `/health` | GET | Check that the server responds |

To edit one entity, read `GET /v1/data`, edit the array in your application and send the complete
array to `PUT /v1/data`. Coordinate writers to prevent one update from overwriting another.
The API has no per-entity PATCH. A restart reloads the configured files and drops API changes.

Use a concrete Cedar policy in `content`. The policy endpoint does not bind template slots such
as `?principal` or `?resource`. This request creates a policy with ID `read`.

```sh
curl -fsS "$base/v1/policies" -H 'Content-Type: application/json' \
  --data-binary '{
    "id": "read",
    "content": "permit(principal == User::\"reader\", action == Action::\"get\", resource);"
  }'
```

Updating it with `PUT /v1/policies/read` takes an object containing just `content`. Reusing
an ID on POST returns HTTP 409. An invalid policy returns HTTP 400. When a schema is set,
the agent validates stored policies and entities against it. The schema endpoint accepts Cedar
schemas in JSON. Convert human-readable Cedar schema syntax to JSON before sending it.

## Configure the server

Command-line flags take precedence over `CEDAR_AGENT_` environment variables, followed by
unprefixed variables. For example, `--port` overrides `CEDAR_AGENT_PORT` and `PORT`.
Invalid or unreadable startup files prevent the server from starting.

| Flag | Environment variable | Purpose |
| --- | --- | --- |
| `--addr` | `CEDAR_AGENT_ADDR` | Bind address. Docker listens on all interfaces by default. |
| `-p, --port` | `CEDAR_AGENT_PORT` | HTTP port, default `8180` |
| `-a, --authentication` | `CEDAR_AGENT_AUTHENTICATION` | Exact `Authorization` header value |
| `-l, --log-level` | `CEDAR_AGENT_LOG_LEVEL` | Logging threshold, default `info` |
| `-s, --schema` | `CEDAR_AGENT_SCHEMA` | Path to the schema |
| `-d, --data` | `CEDAR_AGENT_DATA` | Path to the initial entity array |
| `--policies` | `CEDAR_AGENT_POLICIES` | Path to the initial policy array |

Authentication is optional and off by default. Keep the example on loopback. For deployments,
inject `CEDAR_AGENT_AUTHENTICATION` through your secret manager, restrict network access and
terminate TLS at a trusted proxy. Send a single `Authorization` header matching the configured
value exactly, including any prefix. The same credential grants access to decisions and writes.
Keep management access on the trusted side of your application.

## Verify downloads

For releases with build attestations, use the GitHub CLI to verify a downloaded Linux archive
against this repository. Substitute the ARM64 archive name if needed.

```sh
gh attestation verify cedar-agent-x86_64-unknown-linux-gnu.tar.gz \
  --repo permitio/cedar-agent
```

The [verification script](.github/scripts/verify-release.sh) also checks the source crate,
image index and per-platform inventories. Older downloads may have no attestations.

## Learn more

- [Cedar] and the [Cedar playground] explain the policy language.
- [OPAL] can distribute policy and data updates across multiple agents.
- Review the [changelog](CHANGELOG.md), [contribution guide](CONTRIBUTING.md) and
  [code of conduct](CODE_OF_CONDUCT.md).
- [Open an issue] for a reproducible bug or join the [community]. Report vulnerabilities
  [privately](SECURITY.md).

[Cedar]: https://www.cedarpolicy.com/en
[Cedar playground]: https://www.cedarpolicy.com/en/playground
[CI]: https://github.com/permitio/cedar-agent/actions/workflows/ci.yml
[Releases]: https://github.com/permitio/cedar-agent/releases
[Docker Hub]: https://hub.docker.com/r/permitio/cedar-agent
[crates.io]: https://crates.io/crates/cedar-agent
[rustup]: https://rustup.rs/
[Swagger UI]: http://127.0.0.1:8180/swagger-ui/
[RapiDoc]: http://127.0.0.1:8180/rapidoc/
[OpenAPI JSON]: http://127.0.0.1:8180/v1/openapi.json
[OPAL]: https://docs.opal.ac/tutorials/cedar
[Open an issue]: https://github.com/permitio/cedar-agent/issues
[community]: https://io.permit.io/opalcommunity
