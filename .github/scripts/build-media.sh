#!/usr/bin/env bash
# Run on Ubuntu 24.04 x86_64. Build both programs from the same pinned sources.
set -euo pipefail
target=${1:?expected linux or windows}
ffmpeg_rev=b591b1fc0f69af869a2462963b96ef8aeeb456b6
x264_rev=c24e06c2e184345ceb33eb20a15d1024d9fd3497
out="$PWD/media-bin"
mkdir -p "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
prefix="$work/prefix"
jobs=$(nproc)
xopts=()
fopts=()
suffix=
case "$target" in
  linux)
    # FFmpeg 8.1's OpenSSL BIO references ff_udp_* from udp.o even for TLS.
    fopts+=(--enable-openssl --enable-protocol=udp)
    ;;
  windows)
    suffix=.exe
    xopts+=(--host=x86_64-w64-mingw32 --cross-prefix=x86_64-w64-mingw32-)
    fopts+=(--arch=x86_64 --target-os=mingw32 --enable-cross-compile
      --cross-prefix=x86_64-w64-mingw32- --pkg-config=pkg-config
      --pkg-config-flags=--static --extra-ldflags=-static
      --disable-pthreads --enable-w32threads --enable-schannel)
    export PKG_CONFIG_LIBDIR="$prefix/lib/pkgconfig"
    ;;
  *) exit 2 ;;
esac
fetch_source() {
  local repo=$1 rev=$2 dest=$3
  git init -q --bare "$work/$dest.git"
  git --git-dir="$work/$dest.git" fetch -q --depth=1 "https://github.com/$repo.git" "$rev"
  test "$(git --git-dir="$work/$dest.git" rev-parse FETCH_HEAD)" = "$rev"
  git --git-dir="$work/$dest.git" archive --prefix="$dest/" "$rev" | tar -x -C "$work"
}
# The source asset can also be unpacked next to this script for an offline build.
src=$(cd "$(dirname "$0")" && pwd)
if [[ -f "$src/FFmpeg/configure" && -f "$src/x264/configure" ]]; then
  cp -a "$src/FFmpeg" "$src/x264" "$work/"
else
  fetch_source FFmpeg/FFmpeg "$ffmpeg_rev" FFmpeg
  fetch_source mirror/x264 "$x264_rev" x264
fi
test "$(cat "$work/FFmpeg/RELEASE")" = 8.1.4
cp "$work/FFmpeg/RELEASE" "$work/FFmpeg/VERSION"
if [[ "$target" == linux ]]; then
  cp "$src/build-media.sh" "$work/"
  tar -C "$work" -czf "$out/media-sources.tar.gz" FFmpeg x264 build-media.sh
fi
cd "$work/x264"
./configure --prefix="$prefix" --enable-static --enable-pic --disable-cli \
  --disable-opencl --bit-depth=8 --chroma-format=420 "${xopts[@]}"
make -j"$jobs" install-lib-static
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"
cd "$work/FFmpeg"
./configure --prefix="$prefix" --disable-doc --disable-debug --disable-ffplay \
  --disable-autodetect --enable-gpl --enable-version3 --enable-libx264 \
  --disable-everything --enable-ffmpeg --enable-ffprobe --enable-network \
  --enable-indev=lavfi --enable-filter=testsrc2,sine,scale,aresample,format,aformat \
  --enable-protocol=file,pipe,tcp,tls,rtmp,rtmps \
  --enable-encoder=libx264,aac,wrapped_avframe,pcm_s16le \
  --enable-decoder=wrapped_avframe,pcm_s16le,h264,hevc,aac,mp3,opus,vp8,vp9,mpeg4,mpeg2video \
  --enable-demuxer=flv,live_flv,mov,matroska,avi,mpegts,mpegps,h264,hevc,aac,mp3,wav,ogg,flac,asf,mxf \
  --enable-parser=h264,hevc,aac,mpegaudio,opus,vp8,vp9,av1,mpeg4video,mpegvideo \
  --enable-muxer=flv,mp4,null "${fopts[@]}"
if [[ "$target" == linux ]]; then
  grep -Fx '#define CONFIG_UDP_PROTOCOL 1' config_components.h
fi
for feature in RTMP_PROTOCOL RTMPS_PROTOCOL LAVFI_INDEV TESTSRC2_FILTER SINE_FILTER LIBX264_ENCODER AAC_ENCODER FLV_MUXER; do
  grep -Fx "#define CONFIG_$feature 1" config_components.h
done
make -j"$jobs" "ffmpeg$suffix" "ffprobe$suffix"
for tool in ffmpeg ffprobe; do
  bin="$tool$suffix"
  if [[ "$target" == linux ]]; then
    "./$bin" -version
    if ldd "$bin" | grep -E 'lib(x264|avcodec|avformat|avfilter|avdevice|avutil|swscale|swresample)\.'; then exit 1; fi
  else
    x86_64-w64-mingw32-objdump -p "$bin" | grep 'DLL Name:'
  fi
  gzip -n -9 -c "$bin" > "$out/$tool.gz"
  sha256sum "$bin" | cut -d' ' -f1 > "$out/$tool.sha256"
done
