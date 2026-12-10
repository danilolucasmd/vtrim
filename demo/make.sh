#!/bin/bash
# Rebuilds docs/demo.gif: fetch the footage (once), record vtrim, then add keycaps and captions.
set -euo pipefail
cd "$(dirname "$0")"
[ -f .work/source.mp4 ] || ./fetch.sh
./record.sh
python3 compose.py
