# Cedar Agent

Cedar Agent answers authorization questions over HTTP. Load [Cedar] policies, entities and an
optional schema, then ask whether a principal can perform an action on a resource. Each agent keeps
its state in memory. [OPAL] can load policies and entities into many agents and keep them up to
date.

[CI] · [Releases] · [Docker Hub] · [crates.io] · [Changelog](CHANGELOG.md) ·
[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Apache 2.0](LICENSE)

If you use version 0.2.2 or older, read what [changes with 0.3.0](CHANGELOG.md) before you upgrade.

## Try it

Install [rustup] and curl, clone the repository and start the agent with the example files.

```sh
git clone https://github.com/permitio/cedar-agent.git
cd cedar-agent
cargo run --locked -- --addr 127.0.0.1 \
  --schema examples/schema.json \
  --data examples/data.json \
  --policies examples/policies.json
```

In a second terminal in the same directory, ask whether an administrator can create the example
document. The [request](examples/allowed_authorization_query.json) holds three Cedar IDs.

```sh
base=http://127.0.0.1:8180
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary @examples/allowed_authorization_query.json
```

```json
{
  "decision": "Allow",
  "diagnostics": { "reason": ["admins-policy"], "errors": [] }
}
```

Now ask the same for a viewer. The [policies](examples/policies.json) let viewers only read and
list, so the answer is `Deny`.

```sh
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary @examples/denied_authorization_query.json
```

`Allow` and `Deny` both come with HTTP 200. Your application must check `decision`.

The running agent describes its API in [Swagger UI], in [RapiDoc] and as [OpenAPI JSON].

### Try it with Docker

Build the image from this checkout and mount the examples. Stop the agent from above first, since
both use port 8180.

```sh
docker build -t cedar-agent:local .
docker run --rm -p 127.0.0.1:8180:8180 \
  --mount "type=bind,src=$PWD/examples,dst=/examples,readonly" \
  cedar-agent:local --schema /examples/schema.json \
  --data /examples/data.json --policies /examples/policies.json
```

The image holds one static Linux binary and no shell. It runs as user 65532, who must be able to
read the mounted files.

## Install a release

Each release has a Docker image, Linux archives for x86-64 and ARM64, and a crate. In production,
name the version you want and do not follow `latest`.

- Docker: `permitio/cedar-agent:<version>` on [Docker Hub].
- Linux: `cedar-agent-<architecture>-unknown-linux-gnu.tar.gz` on the [releases][Releases] page.
- Cargo: `cargo install --locked cedar-agent`

Releases from 0.3.0 on have build attestations. Check a download with the GitHub CLI:

```sh
gh attestation verify cedar-agent-x86_64-unknown-linux-gnu.tar.gz --repo permitio/cedar-agent
```

For the image, give `oci://index.docker.io/permitio/cedar-agent:<version>` in place of the file.

## Ask for decisions

### One request

`POST /v1/is_authorized` takes these fields:

| Field | Meaning |
| --- | --- |
| `principal`, `action`, `resource` | Required. Cedar IDs such as `User::"alice"` |
| `context` | Facts about this request, as a JSON object |
| `entities` | Entities to use in place of the stored ones. `[]` stands for none. |
| `additional_entities` | Entities to add to `entities`, or to the stored ones without it |

Entities in a request count only for this request. They must not define an entity ID in two ways, or
the answer is HTTP 400. With a schema, its actions and action groups are part of every decision,
whatever entities the request brings. Take entities only from sources you trust: whoever chooses the
groups of a user chooses their permissions. The agent ignores a field that it does not know, such as
`additionalEntities`, and still decides.

This [example](examples/additional_entities.json) makes a user an administrator for one decision.
The answer is `Allow`. Without `additional_entities` it is `Deny`.

```sh
curl -fsS "$base/v1/is_authorized" -H 'Content-Type: application/json' \
  --data-binary @examples/additional_entities.json
```

In the answer, `diagnostics.reason` names the policies that led to the decision.
`diagnostics.errors` names the policies that failed, for example because an entity does not have an
attribute. Cedar [skips a policy that fails][Cedar authorization], a `forbid` too. Watch for these
errors, and [set a schema](#schema) to find most of them when you store a policy.

### The allowed resources

`POST /v1/allowed_resources` returns the entities of one type that `is_authorized` allows. It takes
`resource_type` in place of `resource`. The other fields are the same. This
[example](examples/allowed_resources_query.json) asks which documents a viewer can get.

```sh
curl -fsS "$base/v1/allowed_resources" -H 'Content-Type: application/json' \
  --data-binary @examples/allowed_resources_query.json
```

```json
{ "resources": ["Document::\"cedar-agent.pdf\""], "errors": [] }
```

- The list holds only entities that are stored or in the request. `is_authorized` can also allow a
  resource that the agent does not know.
- `errors` names each policy that failed for a resource. If it is a `forbid`, the list can hold a
  resource that the policy was meant to remove.
- The UIDs are Cedar text, which `resource` takes as it is. Resolve escapes such as `\'` and `\"`
  before you compare an ID with one of your own.
- The list is a copy of one moment. Ask `is_authorized` before an action that matters.
- The agent evaluates every entity of the type, so the time grows with their number.

### A request with unknown parts (experimental)

`POST /v1/is_authorized_partial` decides as much as it can when you do not know the principal, the
resource or the context yet. It uses Cedar's type-aware partial evaluation, which Cedar calls
[experimental]. A new version of the agent can change the residuals, change the endpoint or remove
it, so pin the version if you depend on it.

The endpoint needs a [schema](#schema) and uses the stored entities. Give `action`, then `principal`
or `principal_type`, and `resource` or `resource_type`. Without `context`, the context is unknown.
Send `{}` if it is empty. This [example](examples/partial_authorization_query.json) leaves the
document open.

A policy that nests more than about 12 `if` expressions whose test the schema may decide returns
HTTP 400 here. Such tests are `principal is User`, `context has ip` and
`principal.role == Role::"admin"`, and each `else if` nests too. Use several policies instead.

```sh
curl -fsS "$base/v1/is_authorized_partial" -H 'Content-Type: application/json' \
  --data-binary @examples/partial_authorization_query.json
```

```json
{
  "decision": null,
  "residuals": [
    {
      "id": "viewers-policy",
      "effect": "permit",
      "content": "permit(principal, action, resource) when { resource == Document::\"cedar-agent.pdf\" };",
      "json": { "effect": "permit", "...": "the same policy in Cedar's JSON format" }
    }
  ]
}
```

`Allow` and `Deny` hold for every value of the unknown parts that fits the schema. `null` is not a
permission. It means that the answer depends on the unknown parts, and `residuals` holds what is
left of the policies that still count.

You can turn the residuals into a filter, such as a database query, if you follow these rules:

- Apply all of them: allow if at least one `permit` is satisfied and no `forbid` is. If you cannot
  translate one of them, refuse everything.
- Use them only for the action, types, known values and entities they were made from. Never store a
  residual as a policy: it has lost its principal, action and resource, and would apply to all.
- A residual that fails does not apply. A missing attribute, a missing entity or a number out of
  range makes the whole policy fail, also inside `!`. This is not the same as `false`. `{}.error`
  stands for a part that always fails.
- Read `json` with a parser that takes deep documents. It nests two levels for each operator of a
  chain, so a limit of 128 levels ends at about 60 operators. `content` is the same policy as text.
- Expect `null` more often than necessary. An entity that is not stored counts as unknown, and Cedar
  does not look for residuals that can never be satisfied.

## Load policies, entities and a schema

Give files at the start, as in the first example, or change the state over HTTP:

| Endpoint | Methods | Purpose |
| --- | --- | --- |
| `/v1/policies` | GET, PUT, POST | Read or replace all policies and templates, or create one |
| `/v1/policies/{id}` | GET, PUT, DELETE | Read, create or replace, or delete one |
| `/v1/links` | GET, PUT, POST | Read or replace all template links, or create one |
| `/v1/links/{id}` | GET, DELETE | Read or delete one link |
| `/v1/data` | GET, PUT, PATCH, DELETE | Read, replace, edit or clear the entities |
| `/v1/data/{uid}` | GET, DELETE | Read or delete one entity |
| `/v1/schema` | GET, PUT, DELETE | Read, replace or clear the schema |

The agent checks each change as a whole. It applies all of it or refuses it with HTTP 400 and
changes nothing. Decisions go on during a change and use the state before it or after it, never a
mix. A restart loads the files again and forgets the changes made over HTTP.

### Policies

`content` holds the Cedar text of one policy. This request creates a policy with the ID `read`:

```sh
curl -fsS "$base/v1/policies" -H 'Content-Type: application/json' \
  --data-binary '{
    "id": "read",
    "content": "permit(principal == User::\"reader\", action == Action::\"get\", resource);"
  }'
```

POST returns HTTP 409 if the ID is taken. `PUT /v1/policies/read` creates or replaces the policy and
takes an object with only `content`.

A policy can nest about 1,000 levels. Brackets and `if` expressions nest, and each operator of a
chain such as `a || b || c` is a level too. For a long list of values, write a set, as in
`[Document::"a", Document::"b"].contains(resource)`.

### Entities

`PUT /v1/data` replaces all entities with an array in Cedar's [entity format]. See the
[example](examples/data.json). To add or change some entities, send only these to `PATCH /v1/data`.
This [example](examples/patch_entities.json) adds a second administrator.

```sh
curl -fsS -X PATCH "$base/v1/data" -H 'Content-Type: application/json' \
  --data-binary @examples/patch_entities.json
```

A stored entity with the same UID is replaced as a whole: attributes and parents that the new
version leaves out are gone. A UID that occurs twice in one PATCH returns HTTP 400.

To read or delete one entity, put its UID in the path, percent-encoded. This is
`User::"admin.2@domain.com"`:

```sh
curl -fsS "$base/v1/data/User%3A%3A%22admin.2%40domain.com%22"
curl -fsS -X DELETE "$base/v1/data/User%3A%3A%22admin.2%40domain.com%22"
```

- Write the UID as Cedar prints it, for example in the answer of `/v1/allowed_resources`, before
  encoding it: `\"`, `\'` and `\\` for a quote, an apostrophe and a backslash in the ID, and
  `\u{200d}` for an invisible character.
- A proxy in front of the agent must pass the path on as it is. If it decodes `%2F`, entities with a
  slash in the ID are not found.
- An entity that names a deleted entity as a parent keeps this parent. Send it again to remove it.
- An action that only the schema defines is not in the list and returns HTTP 404.
- PATCH and DELETE of one entity check the whole list again. With 50,000 entities this takes about
  as long as sending all of them.

### Schema

With a schema, the agent refuses policies and entities that do not fit it. It also refuses an
authorization request whose action, principal type, resource type, `context` or entities do not fit,
with HTTP 400 and the reason. The schema gives values their types, so in entities and `context` an
IP address can be a plain string and an entity reference a plain `{"type": ..., "id": ...}`.

A policy or link that no fitting request can satisfy is stored, for example one whose action does
not apply to its principal type. It has no effect, so the agent logs a warning with its ID.

`PUT /v1/schema` takes the [Cedar schema syntax] as `text/plain`, or the
[JSON form][Cedar JSON schema] as `application/json`. The examples hold the same schema as
[text](examples/schema.cedarschema) and as [JSON](examples/schema.json).

```sh
curl -fsS -X PUT "$base/v1/schema" -H 'Content-Type: text/plain' \
  --data-binary @examples/schema.cedarschema
```

`GET /v1/schema` returns JSON in both cases. A mistake in the text returns HTTP 400 with its line
and column. Warnings, such as a name that hides a built-in type, go to the log.

`DELETE /v1/schema` keeps the entities you sent and removes the actions that only the schema
defined. Values that only the schema typed are plain strings and records from then on.

The text can nest 50 levels. In both forms, action groups and common types that refer to each other
can nest 200 levels.

### Policy templates

A [template][Cedar templates] is a policy with the slots `?principal`, `?resource` or both. It
decides nothing until a link fills its slots. Store templates like policies. `GET /v1/policies`
lists them, and links have endpoints of their own.

These requests replace the example policies with a [template](examples/templates.json) and
[link](examples/links.json) it, so that viewers can read one document. To load the same files at the
start, use `--policies` and `--links`.

```sh
curl -fsS -X PUT "$base/v1/policies" -H 'Content-Type: application/json' \
  --data-binary @examples/templates.json
curl -fsS -X PUT "$base/v1/links" -H 'Content-Type: application/json' \
  --data-binary @examples/links.json
```

This request links the same template for editors. Give `principal` and `resource` exactly if the
template has the slot.

```sh
curl -fsS "$base/v1/links" -H 'Content-Type: application/json' \
  --data-binary '{
    "id": "editors-read-cedar-agent",
    "template_id": "read-document",
    "principal": "Role::\"Editor\"",
    "resource": "Document::\"cedar-agent.pdf\""
  }'
```

- `diagnostics.reason` names the link, not the template.
- Policies, templates and links share their IDs. An ID can belong to only one of them.
- A new text for a template applies to its links too. If its slots no longer fit them, the answer is
  HTTP 400 and names the links.
- If you delete a template or leave it out of `PUT /v1/policies`, its links go too. The agent logs a
  warning with their IDs.
- If [OPAL] loads the templates, send the links with `PUT /v1/links` after that, because `--links`
  needs its templates at the start. An update from OPAL keeps the links of a template unless its
  file is deleted or renamed. After a rename or a restart of the agent, send the links again.
- Each link keeps its own copy of the template's text in memory. Many links are fine if the template
  is small.

## Errors

Every error has the same JSON shape. `code` repeats the HTTP status. This request leaves out a
field:

```sh
curl -sS -X PUT "$base/v1/policies/read" -H 'Content-Type: application/json' --data-binary '{}'
```

```json
{
  "reason": "The request content is not valid",
  "description": "The JSON body does not have the expected shape: missing field `content` (line 1, column 2).",
  "code": 422
}
```

| Status | Meaning |
| --- | --- |
| 400 | The body is not JSON, or the content is refused. `description` says why. |
| 401 | The `Authorization` header is missing or wrong |
| 404 | Unknown path, method or ID, or a body with another `Content-Type` than the endpoint takes |
| 409 | The ID is taken |
| 413 | The body is over the [size limit](#settings) |
| 422 | The body is JSON, but a field is missing or has the wrong type |
| 500 | The agent could not finish the request and made no decision. The log says why. |

## Run it in production

### Settings

| Flag | Environment variable | Purpose |
| --- | --- | --- |
| `--addr` | `CEDAR_AGENT_ADDR` | IP address to listen on, default `127.0.0.1`, in Docker `0.0.0.0` |
| `-p, --port` | `CEDAR_AGENT_PORT` | HTTP port, default `8180` |
| `-a, --authentication` | `CEDAR_AGENT_AUTHENTICATION` | [Token](#tokens) for everything |
| `--decision-authentication` | `CEDAR_AGENT_DECISION_AUTHENTICATION` | [Token](#tokens) for decisions only |
| `-s, --schema` | `CEDAR_AGENT_SCHEMA` | Schema to load, a `.json` or `.cedarschema` file |
| `-d, --data` | `CEDAR_AGENT_DATA` | Entities to load, a `.json` file |
| `--policies` | `CEDAR_AGENT_POLICIES` | Policies and templates to load, a `.json` file |
| `--links` | `CEDAR_AGENT_LINKS` | Template links to load, a `.json` file |
| `--max-body-size` | `CEDAR_AGENT_MAX_BODY_SIZE` | Largest request body, default `32MiB` |
| `-l, --log-level` | `CEDAR_AGENT_LOG_LEVEL` | `off`, `error`, `warn`, `info` (default), `debug` or `trace` |

A flag wins over its variable. All variables but `CEDAR_AGENT_DECISION_AUTHENTICATION`,
`CEDAR_AGENT_LINKS` and `CEDAR_AGENT_MAX_BODY_SIZE` also work without the prefix, as `PORT` for
example. The name with the prefix wins.

The agent does not start with a wrong value, or with a file that is missing or invalid. The message
names the flag or variable, and never shows the value of a variable. Names without the prefix can
belong to another program, so a wrong value there only logs a warning. The exception is a wrong
`AUTHENTICATION`: it stops the start, unless the flag or `CEDAR_AGENT_AUTHENTICATION` sets the
token.

`ROCKET_LIMITS` and `Rocket.toml`, the settings of the web server [Rocket], can also set the `json`
and `string` size limits. `--max-body-size` wins over both.

Long work, such as a change or a decision that brings entities, runs on up to 32 threads, or two for
each CPU if that is more. `ROCKET_MAX_BLOCKING` sets another number. Of the decisions that bring
entities, one for each CPU runs at a time, and at least 8. The others wait, so they do not use more
memory.

### Tokens

Without a token, anyone who can reach the agent can read and change everything. Set
`CEDAR_AGENT_AUTHENTICATION` from your secret manager, restrict who can reach the agent, and end TLS
at a proxy you trust. Clients send exactly this value, with any prefix such as `Bearer`, in one
`Authorization` header. White space at the start or the end of a token is invalid. The agent logs a
warning when it starts without a token.

Give an application that only asks for decisions the value of `CEDAR_AGENT_DECISION_AUTHENTICATION`.
It opens `/v1/is_authorized`, `/v1/allowed_resources` and `/v1/is_authorized_partial`. Everything
else answers it with HTTP 401. It needs the main token beside it and must differ from it. The
answers can still name stored entities, and the residuals of `/v1/is_authorized_partial` show parts
of your policies.

`/`, `/v1/`, `/health`, the API description and its pages `/swagger-ui/` and `/rapidoc/` are open
without a token.

The agent sets no time limit for a request and no limit on the number of connections. If clients you
do not trust can reach it, let the proxy set both.

### Memory

The agent keeps everything in memory. Set a memory limit for the container of 256 MB, plus 100 times
the size of your entities as JSON, plus 600 bytes for each pair of an entity and one of its
ancestors. This has room to replace all entities at once. For example, 50,000 users in one role are
7 MB of JSON and need a limit of about 1 GB.

The pairs matter in deep or wide hierarchies, because Cedar stores for each entity its parents,
their parents and so on. 1,000 users with 1,000 ancestors each are 0.2 MB of JSON but take about 300
MB, and twice that during a change. The same holds for the entity types and action groups of a
schema.

Send large changes one after another. The agent applies them one at a time, and each one that waits
holds its entities in memory. Eight at once with the 50,000 users above took 3 GB.

Entities in a request to a decision endpoint cost memory in the same way while it runs. A request is
refused with HTTP 400 if its entities have more than 1,000,000 ancestors in total. Each entity
counts its parents, their parents and so on. A user in 10 groups that are all in one company has 11.
Ancestors that stored entities already have do not count, but those that `additional_entities` get
from them do. Requests at this limit took up to 340 MB, plus about 65 times the size of their body.
If `additional_entities` hold a deep hierarchy, the request also copies the stored entities.

The number of requests at the same time has no limit. So set [tokens](#tokens) and give them only to
callers you trust.

### Kubernetes

- Use `GET /health` for the probes. The image has no shell for a command.
- For a Service named `cedar-agent`, Kubernetes sets `CEDAR_AGENT_PORT=tcp://...` in the pods of the
  namespace. The agent ignores a port of this form and logs a warning. `enableServiceLinks: false`
  in the pod avoids it.

### Logs

The agent logs to stderr. At `info`, the default, each request adds a few lines with its path, which
can hold the ID of an entity or a policy. They hold no headers and no body. `--log-level warn` turns
these lines off, which makes decisions faster. `ROCKET_LOG_LEVEL` has no effect.

## Learn more

- The [Cedar documentation] explains the policy language, and the [Cedar playground] runs it in the
  browser.
- [OPAL] distributes policies and entities from Git and other sources to many agents.
- [Open an issue] for a bug or join the [community]. Report vulnerabilities
  [privately](SECURITY.md).

[Cedar]: https://www.cedarpolicy.com/
[Cedar authorization]: https://docs.cedarpolicy.com/auth/authorization.html
[Cedar documentation]: https://docs.cedarpolicy.com/
[Cedar JSON schema]: https://docs.cedarpolicy.com/schema/json-schema.html
[Cedar playground]: https://www.cedarpolicy.com/en/playground
[Cedar schema syntax]: https://docs.cedarpolicy.com/schema/human-readable-schema.html
[Cedar templates]: https://docs.cedarpolicy.com/policies/templates.html
[CI]: https://github.com/permitio/cedar-agent/actions/workflows/ci.yml
[community]: https://io.permit.io/opalcommunity
[crates.io]: https://crates.io/crates/cedar-agent
[Docker Hub]: https://hub.docker.com/r/permitio/cedar-agent
[entity format]: https://docs.cedarpolicy.com/auth/entities-syntax.html
[experimental]: https://github.com/cedar-policy/rfcs/blob/main/README.md#experimental-features
[OPAL]: https://docs.opal.ac/tutorials/cedar
[Open an issue]: https://github.com/permitio/cedar-agent/issues
[OpenAPI JSON]: http://127.0.0.1:8180/v1/openapi.json
[RapiDoc]: http://127.0.0.1:8180/rapidoc/
[Releases]: https://github.com/permitio/cedar-agent/releases
[Rocket]: https://rocket.rs/guide/v0.5/configuration/
[rustup]: https://rustup.rs/
[Swagger UI]: http://127.0.0.1:8180/swagger-ui/
