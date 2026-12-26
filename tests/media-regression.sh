#!/usr/bin/env bash
# Board-side userspace regression: exercise Request API and stateful M2M in parallel.
set -euo pipefail
export LC_ALL=C
for cmd in ffmpeg ffprobe gst-launch-1.0 v4l2-ctl; do
    command -v "$cmd" >/dev/null || { echo "Missing $cmd" >&2; exit 1; }
done
for video in /sys/class/video4linux/video*; do
    case $(<"$video/name") in
        hi1910b-venc-pool) encoder=/dev/${video##*/} ;;
        hi1910b_vdec_pool) decoder=/dev/${video##*/}; media=("$video"/device/media*) ;;
    esac
done
: "${encoder:?No VEDU pool}" "${decoder:?No VDH pool}" "${media[0]:?No media graph}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
# No crop or stride padding: both outputs can be compared as raw frames.
frames=24
ff=(ffmpeg -nostdin -v error -threads 2)
"${ff[@]}" -f lavfi -i testsrc2=size=640x384:rate=24 -frames:v "$frames" -pix_fmt nv12 -f rawvideo input.nv12
input=(-f rawvideo -s 640x384 -pix_fmt nv12 -r 24 -i input.nv12)
"${ff[@]}" "${input[@]}" -pix_fmt yuv420p -c:v libx264 -threads 2 \
    -x264-params slices=4:bframes=2:ref=2:keyint=12 -f h264 multi.h264
for depth in 8 10; do
    pix=yuv420p
    if [[ $depth == 10 ]]; then pix=yuv420p10le; fi
    "${ff[@]}" "${input[@]}" -pix_fmt "$pix" -c:v libx265 \
        -x265-params pools=none:frame-threads=1:log-level=error:bframes=2:keyint=12 -f hevc "$depth.h265"
done

decode() {
    local clip=$1 suffix=$2 gstfmt=$3 codec=${1##*.} pix=nv12
    if [[ $gstfmt == P010_10LE ]]; then pix=p010le; fi
    timeout 45 gst-launch-1.0 -q filesrc location="$clip" ! "${codec}parse" ! \
        "v4l2sl${codec}dec" media-device="/dev/${media[0]##*/}" video-device="$decoder" ! \
        "video/x-raw,format=$gstfmt" ! filesink location="$suffix.hw"
    "${ff[@]}" -i "$clip" -pix_fmt "$pix" -f rawvideo "$suffix.sw"
    test -s "$suffix.sw"
    cmp "$suffix.sw" "$suffix.hw"
    echo "VDH $clip ($pix): byte-exact"
}

encode() {
    local fmt=$1 suffix=$2 expected=${1,,} result
    timeout 45 v4l2-ctl -d "$encoder" \
        --set-fmt-video-out=width=640,height=384,pixelformat=NV12 \
        --set-fmt-video=width=640,height=384,pixelformat="$fmt" \
        --stream-out-mmap=4 --stream-mmap=4 --stream-count="$frames" \
        --stream-from=input.nv12 --stream-to="$suffix.$expected"
    result=$(ffprobe -v error -count_frames -show_entries stream=codec_name,width,height,nb_read_frames \
        -of csv=p=0 "$suffix.$expected")
    [[ $result == "$expected,640,384,$frames" ]] || { echo "Unexpected $suffix: $result" >&2; return 1; }
    "${ff[@]}" -xerror -i "$suffix.$expected" -f null -
    echo "VEDU $suffix: $result"
}

decode multi.h264 h264a NV12 & pids=("$!")
decode 8.h265 main NV12 & pids+=("$!")
decode 10.h265 main10 P010_10LE & pids+=("$!")
decode multi.h264 h264b NV12 & pids+=("$!")
encode H264 avc1 & pids+=("$!")
encode HEVC hevc & pids+=("$!")
encode H264 avc2 & pids+=("$!")
rc=0
for pid in "${pids[@]}"; do wait "$pid" || rc=1; done
exit "$rc"
