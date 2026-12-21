#!/usr/bin/env bash
set -euo pipefail

candidate="$RUNNER_TEMP/candidate"
destination=$(mktemp -d "$RUNNER_TEMP/verify.XXXXXXXX")
cd "$destination"
gh release download "$RELEASE_TAG" --repo "$GITHUB_REPOSITORY" --pattern 'cedar-agent-*.tar.gz'
crate="cedar-agent-${RELEASE_TAG#v}.crate"
curl -fsSL --proto '=https' --retry 5 --max-time 60 \
  "https://static.crates.io/crates/cedar-agent/$crate" -o "$crate"
verify=(--repo "$GITHUB_REPOSITORY" --source-digest "$GITHUB_SHA")
cmp "$candidate/target/package/$crate" "$crate"
gh attestation verify "$crate" "${verify[@]}"
for archive in "$candidate"/cedar-agent-*.tar.gz; do
  cmp "$archive" "${archive##*/}"
  gh attestation verify "${archive##*/}" "${verify[@]}"
done

image=index.docker.io/permitio/cedar-agent
skopeo inspect --raw "docker://docker.io/permitio/cedar-agent:$RELEASE_TAG" |
  cmp - "$candidate/index.json"
gh attestation verify "oci://$image@$INDEX" "${verify[@]}"
for digest in "$AMD64" "$ARM64"; do
  gh attestation verify "oci://$image@$digest" "${verify[@]}" \
    --predicate-type https://cyclonedx.org/bom
done
