#!/bin/sh
# Runs a command in a running VM, or opens a shell:
#   PORT=2223 ./ssh.sh hostname
exec ssh -p "${PORT:-2222}" -i "$(dirname "$0")/vmkey" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  -o LogLevel=ERROR -o ConnectTimeout=5 tester@127.0.0.1 "$@"
