#!/bin/sh
# Types text and Enter in a running VM, such as the disk passphrase at boot:
#   ./type.sh disk dotstest
cd "$(dirname "$0")" || exit 1
name=$1
{
  printf '%s' "$2" | fold -w1 | while read -r key || [ -n "$key" ]; do echo "sendkey $key"; sleep 0.1; done
  echo "sendkey ret"
} | socat - "unix-connect:$name.sock" >/dev/null
