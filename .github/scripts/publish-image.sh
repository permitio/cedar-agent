#!/usr/bin/env bash
set -euo pipefail

cd "$RUNNER_TEMP/candidate"
repository=docker://docker.io/permitio/cedar-agent
skopeo login --get-login docker.io >/dev/null
skopeo copy --all --preserve-digests --retry-times 3 \
  oci-archive:image.tar "$repository:$RELEASE_TAG"
skopeo inspect --raw "$repository:$RELEASE_TAG" | cmp - index.json

if [[ $RELEASE_PRERELEASE == false ]]; then
  latest=$(gh api "repos/$GITHUB_REPOSITORY/releases/latest" --jq .tag_name)
  if [[ $latest == "$RELEASE_TAG" ]]; then
    skopeo copy --all --preserve-digests --retry-times 3 \
      oci-archive:image.tar "$repository:latest"
  fi
fi
