#!/bin/sh
# Prints what the changelog says about VERSION, or about Unreleased.
set -eu

[ $# = 1 ] || { echo "usage: $0 VERSION" >&2; exit 2; }
cd "$(dirname "$0")/.."
awk -v heading="## [$1]" 'index($0, "## [") == 1 { shows = index($0, heading) == 1; next } shows' CHANGELOG.md
