#!/bin/sh
# Packs target/release/kibitz with its licenses into dist. FFMPEG is the folder that ffmpeg.sh has filled.
set -eu

cd "$(dirname "$0")/.."
version=$(cargo pkgid -p kibitz-gpui | sed 's/.*[#@]//')
name=kibitz-$version-$(uname -m)
rm -rf dist
mkdir dist

licenses() {
    mkdir -p "$1"
    cp "$FFMPEG"/licenses/* "$1"
    cp LICENSE "$1/Kibitz.txt"
    cp crates/kibitz/files/icons/LICENSE "$1/Lucide.txt"
    cp crates/kibitz/files/schemes/LICENSE "$1/Tinted Theming.txt"
    cargo about generate --locked --fail -c release/about.toml -o "$1/crates.txt" release/about.hbs
}

case $(uname) in
Darwin)
    contents=dist/Kibitz.app/Contents
    mkdir -p "$contents/MacOS"
    cp target/release/kibitz "$contents/MacOS"
    strip -S "$contents/MacOS/kibitz"
    sed "s/VERSION/$version/" release/Info.plist >"$contents/Info.plist"
    licenses "$contents/Resources/licenses"
    codesign --force --sign - dist/Kibitz.app
    ditto -c -k --keepParent dist/Kibitz.app "dist/$name-macos.zip"
    rm -r dist/Kibitz.app
    ;;
*)
    folder=dist/$name-linux
    mkdir "$folder"
    cp target/release/kibitz release/kibitz.desktop "$folder"
    strip --strip-debug "$folder/kibitz"
    licenses "$folder/licenses"
    tar -C dist -cf - "$name-linux" | zstd -q -19 -o "$folder.tar.zst"
    rm -r "$folder"
    ;;
esac
