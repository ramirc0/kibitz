#!/bin/sh
# Gives the code a version between the last release and the next one. NUMBER has to grow with each change.
set -eu

[ $# = 1 ] || { echo "usage: $0 NUMBER" >&2; exit 2; }
cd "$(dirname "$0")/.."
version=$(cargo pkgid -p kibitz-gpui | sed 's/.*[#@]//')
next=${version%.*}.$((${version##*.} + 1))-dev.$1
sed "s/^version = \"$version\"\$/version = \"$next\"/" Cargo.toml >Cargo.toml.new
mv Cargo.toml.new Cargo.toml
cargo update --workspace
