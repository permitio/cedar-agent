#!/usr/bin/env bash
set -euo pipefail

cd "$RUNNER_TEMP/candidate"
assets=$(gh api "repos/$GITHUB_REPOSITORY/releases/tags/$RELEASE_TAG" --jq .assets)
for file in cedar-agent-*.tar.gz; do
  checksum=$(jq -er --arg name "$file" '
    [.[] | select(.name == $name)] |
    if length == 0 then "missing" else .[0].digest end
  ' <<<"$assets")
  if [[ $checksum == missing ]]; then
    gh release upload "$RELEASE_TAG" "$file" --repo "$GITHUB_REPOSITORY"
  else
    printf '%s  %s\n' "${checksum#sha256:}" "$file" | sha256sum --check -
  fi
done
