#!/bin/bash
# Serves lm and a config repo to the test VMs, so that nothing has to be public:
#   ./serve.sh <config repo>
# The release is built from this checkout. The config repo is served as a bare
# copy that accepts pushes, so the original never changes. Stop it with Ctrl+C.
set -euo pipefail
config=$(git -C "${1:?usage: serve.sh <config repo>}" rev-parse --show-toplevel)
cd "$(dirname "$0")"
port=${HTTP_PORT:-8099} git_port=${GIT_PORT:-9418}
served=$PWD/served name=$(basename "$config")

cargo build --release
rm -rf "$served"
mkdir -p "$served"/{www,git}
cp ../../install.sh "$served/www/"
cp "$(cargo metadata --format-version 1 --no-deps | jq -r .target_directory)/release/lm" "$served/www/lm-x86_64-linux"
(cd "$served/www" && sha256sum lm-x86_64-linux >lm-x86_64-linux.sha256)
git clone -q --bare "$config" "$served/git/$name.git"
git init -q --bare "$served/git/empty.git"

trap 'kill 0' EXIT
# A VM reaches the loopback address of this machine as 10.0.2.2.
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$served/www" &
git daemon --reuseaddr --listen=127.0.0.1 --port="$git_port" --base-path="$served/git" --export-all --enable=receive-pack &
at=git://10.0.2.2
[[ $git_port == 9418 ]] || at+=:$git_port
cat <<TEXT
In a VM, set up from $name:
  curl -fsSL http://10.0.2.2:$port/install.sh | LM_RELEASE_URL=http://10.0.2.2:$port bash -s -- $at/$name.git
Or create a new config, with $at/empty.git as its remote:
  curl -fsSL http://10.0.2.2:$port/install.sh | LM_RELEASE_URL=http://10.0.2.2:$port bash
TEXT
wait
