#!/usr/bin/env bash
# Build the bundled userspace network helper beside the selected Pond executable.
set -euo pipefail
repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
output_dir="${1:-${repo_root}/target/release}"
mkdir -p "$output_dir"
output_dir="$(cd "$output_dir" && pwd)"
# shellcheck source=lib/go-setup.sh
source "$repo_root/scripts/lib/go-setup.sh"
# The Go `giap.sh go` found or downloaded need not be on the caller's PATH; without one, PATH's go.
go_use_repo "$repo_root/native/pondnet/go.mod" >/dev/null || true
command -v go >/dev/null || { echo "no go to build pondnet with: bash scripts/giap.sh go finds or downloads one" >&2; exit 1; }
cd "$repo_root/native/pondnet"
# go.mod pins the toolchain and go.sum pins every module. No system VPN installation.
CGO_ENABLED=0 go build -mod=readonly -trimpath -ldflags='-s -w' -o "$output_dir/pondnet" ./cmd/pondnet
# The Pond refuses a helper anyone but its owner could replace. Ubuntu's default umask
# (002, the Jetson's included) would otherwise leave it group-writable.
chmod 0755 "$output_dir/pondnet"
printf 'Bundled network helper ready: %s/pondnet\n' "$output_dir"
