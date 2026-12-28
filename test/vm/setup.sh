#!/bin/sh
# One-time setup for the fresh-install test: Omarchy ISO, an SSH key for the VM,
# and the disk that answers the installer's questions. The passwords are
# throwaway: the disk passphrase and the user password are "dotstest".
set -e
cd "$(dirname "$0")"
if [ ! -f omarchy.iso ]; then
  curl -fL --retry 3 -C - -o omarchy.iso.part https://iso.omarchy.org/omarchy-4.6.1-x86.iso
  mv omarchy.iso.part omarchy.iso
fi
[ -f vmkey ] || ssh-keygen -q -t ed25519 -N "" -C vmtest -f vmkey
cp vmkey.pub cidata/authorized_keys
xorriso -as mkisofs -quiet -o cidata.iso -V cidata -J -r cidata
echo "ready: ./run.sh; then ssh -p 2222 -i vmkey tester@127.0.0.1"
