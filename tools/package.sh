#!/usr/bin/env bash
# Makes the archives cargo-packager does not:
#   tools/package.sh zip [profile]   Windows portable ZIP from target/<profile>/rglight.exe
#   tools/package.sh tar [profile]   Linux tar.gz from target/<profile>/rglight
# The profile is `release` unless given (the release workflow uses `dist`). Build first with
# `cargo build --release -p rglight-app`. Archives go to target/packages.
# Each holds the program, the licences, README.md and the example luminaire files.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)"
out="target/packages"
mkdir -p "$out"
bin="target/${2:-release}"

stage_files() {
    rm -rf "$1" && mkdir -p "$1/examples"
    cp LICENSE-MIT LICENSE-APACHE README.md "$1/"
    cp examples/*.ies "$1/examples/"
}

case "${1:-}" in
    zip)
        name="rglight_${version}_windows_x64"
        stage="target/stage/$name"
        stage_files "$stage"
        cp "$bin/rglight.exe" "$stage/"
        rm -f "$out/$name.zip"
        powershell -NoProfile -Command \
            "Compress-Archive -Path '$stage' -DestinationPath '$out/$name.zip'"
        echo "$out/$name.zip"
        ;;
    tar)
        name="rglight_${version}_linux_x64"
        stage="target/stage/$name"
        stage_files "$stage"
        cp "$bin/rglight" "$stage/"
        chmod 755 "$stage/rglight"
        tar -C target/stage -czf "$out/$name.tar.gz" "$name"
        echo "$out/$name.tar.gz"
        ;;
    *)
        echo "usage: tools/package.sh zip|tar [profile]" >&2
        exit 2
        ;;
esac
