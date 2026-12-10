#!/bin/bash
# Downloads the Sintel trailer (CC BY 3.0, Blender Foundation) and cuts the demo source from it.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p .work/download
if [ ! -f .work/download/sintel.mp4 ]; then
    curl -sSL -o .work/download/sintel.mp4 https://download.blender.org/durian/trailer/sintel_trailer-720p.mp4
fi
ffmpeg -v error -y -ss 12 -to 42 -i .work/download/sintel.mp4 -vf crop=1280:544:0:88 \
    -c:v libx264 -crf 18 -g 48 -c:a aac -b:a 160k .work/source.mp4
