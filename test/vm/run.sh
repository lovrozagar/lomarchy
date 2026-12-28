#!/bin/sh
# Boots a test VM. A missing disk means a fresh install.
#   NAME=second PORT=2223 ./run.sh   runs another one next to the first
cd "$(dirname "$0")" || exit 1
name=${NAME:-disk} port=${PORT:-2222}
[ -f "$name.qcow2" ] || {
  qemu-img create -q -f qcow2 "$name.qcow2" 100G
  cp /usr/share/edk2/x64/OVMF_VARS.4m.fd "$name.fd"
}
exec qemu-system-x86_64 -name "lmtest-$name" -enable-kvm -machine q35 -cpu host -smp "${CPUS:-4}" -m "${MEMORY:-6G}" \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd \
  -drive if=pflash,format=raw,file="$name.fd" \
  -drive file="$name.qcow2",if=none,id=hd0,format=qcow2,cache=unsafe -device virtio-blk-pci,drive=hd0,bootindex=1 \
  -drive file=omarchy.iso,media=cdrom,readonly=on,if=none,id=cd0 -device ide-cd,drive=cd0,bus=ide.0,bootindex=2 \
  -drive file=cidata.iso,media=cdrom,readonly=on,if=none,id=cd1 -device ide-cd,drive=cd1,bus=ide.1 \
  -nic "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:$port-:22" \
  -vga virtio -display none -monitor "unix:$name.sock,server,nowait" -serial "file:$name.log"
