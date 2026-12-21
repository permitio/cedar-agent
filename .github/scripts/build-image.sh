#!/usr/bin/env bash
set -euo pipefail

candidate="$RUNNER_TEMP/candidate"
mkdir -p target/{amd64,arm64}/release
mv "$candidate/container-x86_64" target/amd64/release/cedar-agent
mv "$candidate/container-aarch64" target/arm64/release/cedar-agent
chmod 0555 target/{amd64,arm64}/release/cedar-agent

# The prebuilt target only copies the two native binaries. No emulation or second compilation.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
docker buildx build --target prebuilt --platform linux/amd64,linux/arm64 \
  --pull --no-cache --provenance=false --tag permitio/cedar-agent:candidate \
  --output "type=oci,dest=$candidate/image.tar,rewrite-timestamp=true" .

cd "$candidate"
test -s target/package/cedar-agent-*.crate
skopeo inspect --raw oci-archive:image.tar >index.json
jq -e '
  [.manifests[] | select(.platform.os == "linux") | .platform.architecture]
  | sort == ["amd64","arm64"]
' index.json

for arch in amd64 arm64; do
  archive="$RUNNER_TEMP/$arch.tar"
  skopeo copy --quiet --override-os linux --override-arch "$arch" \
    oci-archive:image.tar "docker-archive:$archive:permitio/cedar-agent:$arch"
  report="$RUNNER_TEMP/$arch.json"
  trivy image --input "$archive" --scanners vuln --list-all-pkgs --format json \
    --output "$report" --ignore-unfixed --severity HIGH,CRITICAL
  jq -e '[.Results[].Packages[]?] | length > 0' "$report"
  if ! jq -e '[.Results[].Vulnerabilities[]?] | length == 0' "$report"; then
    jq -r '.Results[].Vulnerabilities[]? | [.PkgName,.VulnerabilityID,.FixedVersion] | @tsv' \
      "$report" >&2
    exit 1
  fi
  trivy image --input "$archive" --format cyclonedx --output "$arch.cdx.json"
  jq -e '.bomFormat == "CycloneDX" and (.components | length > 0)' "$arch.cdx.json"
done

export LC_ALL=C
sha256sum -- cedar-agent-*.tar.gz target/package/*.crate image.tar index.json *.cdx.json >SHA256SUMS
echo "sha256=$(sha256sum SHA256SUMS | cut -d' ' -f1)" >>"$GITHUB_OUTPUT"
