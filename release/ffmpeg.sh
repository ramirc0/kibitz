#!/bin/sh
# Builds a static FFmpeg into FOLDER, with only the parts that Kibitz uses and none under the GPL.
set -eu

[ $# = 1 ] || { echo "usage: $0 FOLDER" >&2; exit 2; }
mkdir -p "$1"
prefix=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

fetch() {
    curl -fsSL --retry 3 -o "$2.tar.xz" "$1"
    echo "$3  $2.tar.xz" | shasum -a 256 -c -
    mkdir "$2"
    tar -xf "$2.tar.xz" -C "$2" --strip-components 1
}

fetch https://downloads.videolan.org/pub/videolan/dav1d/1.6.0/dav1d-1.6.0.tar.xz dav1d \
    bf6e056c1260cd0de03bacc41a49c738809750c7c3544ec2629070dc512562b7
fetch https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz ffmpeg \
    1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433

meson setup dav1d/build dav1d --prefix "$prefix" --libdir lib --buildtype release \
    --default-library static -Denable_tools=false -Denable_tests=false
meson install -C dav1d/build

case $(uname) in
Darwin) chip=videotoolbox system='--enable-videotoolbox' ;;
*) chip=vaapi system='--enable-vaapi --enable-libdrm' ;;
esac

cd ffmpeg
# shellcheck disable=SC2086
PKG_CONFIG_PATH="$prefix/lib/pkgconfig" ./configure --prefix="$prefix" --enable-pic \
    --disable-everything --disable-autodetect --disable-programs --disable-doc --disable-network \
    --disable-avdevice --disable-avfilter --enable-libdav1d $system \
    --enable-protocol=file --enable-demuxer=mpegts,mov --enable-muxer=mp4 \
    --enable-decoder=aac,h264,hevc,av1,libdav1d --enable-parser=aac,h264,hevc,av1 \
    --enable-bsf=aac_adtstoasc,extract_extradata,h264_mp4toannexb,hevc_mp4toannexb \
    --enable-hwaccel="h264_$chip,hevc_$chip,av1_$chip"
make -j"$(getconf _NPROCESSORS_ONLN)" install

mkdir -p "$prefix/licenses"
cp COPYING.LGPLv2.1 "$prefix/licenses/FFmpeg.txt"
cp ../dav1d/COPYING "$prefix/licenses/dav1d.txt"
