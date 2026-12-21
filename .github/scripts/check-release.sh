#!/usr/bin/env bash
set -euo pipefail

release_version=$(cargo metadata --locked --no-deps --format-version 1 |
  jq -er '.packages | select(length == 1) | .[0] | select(.name == "cedar-agent") | .version')
number='(0|[1-9][0-9]*)'
stable="^$number\\.$number\\.$number"
if [[ ${RELEASE_TAG#v} != "$release_version" ]]; then
  echo 'The release tag must match the version committed in Cargo.toml.' >&2
  exit 1
fi
if [[ $RELEASE_PRERELEASE == true ]]; then
  pattern="$stable-(alpha|beta|rc)\\.$number$"
else
  pattern="$stable$"
fi
if [[ ! $release_version =~ $pattern ]]; then
  echo 'Check the SemVer tag and prerelease flag before publishing.' >&2
  exit 1
fi

cd "$RUNNER_TEMP/candidate"
files=(
  cedar-agent-aarch64-unknown-linux-gnu.tar.gz
  cedar-agent-x86_64-unknown-linux-gnu.tar.gz
  "target/package/cedar-agent-$release_version.crate"
  image.tar index.json amd64.cdx.json arm64.cdx.json
)
for file in "${files[@]}"; do
  test -s "$file"
done
printf '%s  %s\n' "$EXPECTED_SHA256" SHA256SUMS | sha256sum --check -
sha256sum "${files[@]}" | cmp - SHA256SUMS
for arch in amd64 arm64; do
  digest=$(jq -er --arg arch "$arch" '
    [.manifests[] | select(.platform.os == "linux" and .platform.architecture == $arch)]
    | select(length == 1) | .[0].digest | select(test("^sha256:[0-9a-f]{64}$"))
  ' index.json)
  echo "$arch=$digest" >>"$GITHUB_OUTPUT"
done
echo "index=sha256:$(sha256sum index.json | cut -d' ' -f1)" >>"$GITHUB_OUTPUT"
echo "version=$release_version" >>"$GITHUB_OUTPUT"
