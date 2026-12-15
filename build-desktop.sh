#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")"

case "$*" in
    '') profile=debug ;;
    --release) profile=release ;;
    *) echo "Usage: $0 [--release]" >&2; exit 2 ;;
esac

# Some Cargo builds always write to the manifest's own target directory.
for crate in workspace-servo workspace-xray; do
    cargo build --locked "$@" --manifest-path "crates/$crate/Cargo.toml" --target-dir "$PWD/crates/$crate/target"
done
cargo build --locked "$@" -p nsh-app-workspace --bin workspace --target-dir "$PWD/target"

out="target/$profile"
stage=$(mktemp -d "$out/.desktop.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
install -m 755 "crates/workspace-servo/target/$profile/workspace-servo" "$stage/"
install -m 755 "crates/workspace-xray/target/$profile/workspace-cloud" "$stage/"
mv -f -- "$stage/workspace-servo" "$stage/workspace-cloud" "$out/"
