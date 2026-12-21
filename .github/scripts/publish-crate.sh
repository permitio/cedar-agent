#!/usr/bin/env bash
set -euo pipefail

crate="target/package/cedar-agent-$VERSION.crate"
tested="$RUNNER_TEMP/candidate/$crate"
cargo package --locked --no-verify
if ! cmp -s "$tested" "$crate"; then
  echo 'Cargo did not reproduce the tested crate. Nothing was uploaded.' >&2
  exit 1
fi

# A retry must never upload an already published version.
checksum=$(curl -fsSL --proto '=https' --max-time 30 --retry 3 \
  https://index.crates.io/ce/da/cedar-agent |
  jq -esr --arg version "$VERSION" '
    select(length > 0 and all(.name == "cedar-agent" and (.vers | type == "string")))
    | [.[] | select(.vers == $version)]
    | if length == 0 then "missing" else .[0].cksum end')
if [[ "$checksum" == missing ]]; then
  # The candidate job already built and tested the package without publishing permissions.
  cargo publish --locked --no-verify
else
  printf '%s  %s\n' "$checksum" "$tested" | sha256sum --check -
fi
