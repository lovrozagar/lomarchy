#!/bin/sh
# Saves a screenshot of a running VM: ./shot.sh [disk name]
cd "$(dirname "$0")" || exit 1
name=${1:-disk}
echo "screendump $PWD/$name.ppm" | socat - "unix-connect:$name.sock" >/dev/null
sleep 1
magick "$name.ppm" -resize 1024x "$name.png" && echo "$PWD/$name.png"
