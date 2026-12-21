#!/usr/bin/env bash
set -euo pipefail

# The scanner jobs run on Linux x86-64. Cargo Auditable runs on both native builders.
if (($# == 0)); then
  echo 'Specify at least one tool to install.' >&2
  exit 2
fi
destination="$RUNNER_TEMP/bin"
mkdir -p "$destination"
for tool in "$@"; do
  members=("$tool")
  case "$tool" in
  gitleaks)
    base=gitleaks/gitleaks/releases/download/v8.30.1
    asset=gitleaks_8.30.1_linux_x64.tar.gz
    checksum=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb
    ;;
  cargo-auditable)
    base=rust-secure-code/cargo-auditable/releases/download/v0.7.8
    machine=$(uname -m)
    asset="cargo-auditable-$machine-unknown-linux-gnu.tar.xz"
    case "$machine" in
    x86_64) checksum=b45933cd4e6ad7be0b70bf62de81efd7ff33c6d254bfba059137aa0a6a9b6783 ;;
    aarch64) checksum=a5c316bafde3585b85c55c568dbb9153f144f7dbbaa6c663c2a9037e3df66fe9 ;;
    *)
      echo "Unsupported Linux build architecture: $machine" >&2
      exit 2
      ;;
    esac
    members=(--strip-components=1 "${asset%.tar.xz}/cargo-auditable")
    ;;
  cargo-audit)
    base=rustsec/rustsec/releases/download/cargo-audit/v0.23.0
    asset=cargo-audit-x86_64-unknown-linux-gnu-v0.23.0.tgz
    checksum=b77993532b253fcbf550996d7716465ec3d734d4e74e7f87bfb65a19add0fb59
    members=(--strip-components=1 "${asset%.tgz}/cargo-audit")
    ;;
  cargo-deny)
    base=EmbarkStudios/cargo-deny/releases/download/0.22.3
    asset=cargo-deny-0.22.3-x86_64-unknown-linux-musl.tar.gz
    checksum=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
    members=(--strip-components=1 "${asset%.tar.gz}/cargo-deny")
    ;;
  trivy)
    base=aquasecurity/trivy/releases/download/v0.77.0
    asset=trivy_0.77.0_Linux-64bit.tar.gz
    checksum=c9504e6ff8184b91e8e7266c84ad8538f76347f1e5488e07cb083855883cd9a6
    ;;
  *)
    echo "Unknown tool: $tool" >&2
    exit 2
    ;;
  esac
  archive="$RUNNER_TEMP/$asset"
  curl --fail --silent --show-error --location --proto '=https' --retry 3 --max-time 120 \
    "https://github.com/$base/$asset" --output "$archive"
  printf '%s  %s\n' "$checksum" "$archive" | sha256sum --check -
  tar -xf "$archive" -C "$destination" "${members[@]}"
  test -x "$destination/$tool"
done
echo "$destination" >>"$GITHUB_PATH"
