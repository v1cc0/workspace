#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

if (( $# > 1 )); then
    printf 'Usage: %s [ssh-host]\n' "$0" >&2
    exit 2
fi

host=${1:-}
if [[ -z $host ]]; then
    host=$(python3 -c 'import tomllib; print(tomllib.load(open(".cargo-remote.toml", "rb"))["remote"][0]["host"])')
fi

# Capture tracked working-tree edits without changing the index contents or stash list.
snapshot=$(git stash create)
read -r -d '' remote_build <<'SH' || true
umask 077
build_root="$HOME/.cache/workspace-remote"
mkdir -p "$build_root"
exec 9>"$build_root/build.lock"
flock 9
incoming=$(mktemp -d "$build_root/source.XXXXXXXX")
trap "rm -rf -- \"\$incoming\"" EXIT
tar -xf - -C "$incoming"
mkdir -p "$build_root/source"
# Keep file modification times when contents match so Cargo can reuse builds.
rsync -rlpc --delete -- "$incoming/" "$build_root/source/"
cd "$build_root/source"
cargo build --release --locked --workspace --target-dir "$build_root/target"
cargo build --release --locked --manifest-path crates/workspace-xray/Cargo.toml --bin workspace-cloud --target-dir "$build_root/target"
cargo build --release --locked --manifest-path crates/workspace-servo/Cargo.toml --target-dir "$build_root/target"
printf "%s\n" "Release binaries: $build_root/target/release"
SH

git archive "${snapshot:-HEAD}" | ssh -o BatchMode=yes -- "$host" "sh -ec '$remote_build'"
