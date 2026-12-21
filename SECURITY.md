# Security policy

We support the latest stable release of Cedar Agent. For older versions, upgrade to the latest
stable release and check whether the issue still applies. Reports about unreleased changes on
`main` are welcome.

## Report a vulnerability

Use [Report a vulnerability][private] on GitHub. If private reporting is unavailable,
email <support@permit.io> and request a private security conversation. Keep details out of
public issues and pull requests.

Include the affected version, deployment method, expected and observed behavior, and a minimal
example with synthetic entities and policies. Remove tokens, user data and private policy details.
If a credential is exposed, contact its owner through a private channel so they can rotate it.

## Disclosure process

Maintainers review the report privately and agree on a disclosure timeline with the reporter
during triage. After confirming the issue, maintainers work on a fix and share mitigation
guidance where needed. Coordinate public disclosure with maintainers so users can apply a
patch or mitigation before technical details are published.

[private]: https://github.com/permitio/cedar-agent/security/advisories/new
