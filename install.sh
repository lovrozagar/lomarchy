#!/bin/bash
# Installs lm, the lomarchy program, and starts `lm init`.
#
#   curl -fsSL https://raw.githubusercontent.com/lovrozagar/lomarchy/main/install.sh | bash
#
# Arguments go to `lm init`, for example a config repo:
#
#   curl -fsSL <the same address> | bash -s -- me/setup --yes
#
# LM_RELEASE_URL changes where the release is taken from.

set -euo pipefail

fail() {
  echo "lomarchy: $*" >&2
  exit 1
}

# Everything is in a function that the last line calls, so a download that stops
# halfway runs nothing.
main() {
  local base=${LM_RELEASE_URL:-https://github.com/lovrozagar/lomarchy/releases/latest/download}
  local asset=lm-x86_64-linux
  local bin=$HOME/.local/bin
  local system tool

  system="$(uname -s) $(uname -m)"
  [[ $system == "Linux x86_64" ]] || fail "lm runs on x86_64 Linux only; this is $system"
  for tool in curl sha256sum; do
    command -v "$tool" >/dev/null || fail "$tool is needed and not installed"
  done

  echo "Installing lm to ~/.local/bin"
  mkdir -p "$bin"
  # In the same folder, so that the last step is one rename. Not local, because
  # the trap runs after this function.
  scratch=$(mktemp -d "$bin/.lm-install-XXXXXX")
  trap 'rm -rf "$scratch"' EXIT
  local file
  for file in "$asset" "$asset.sha256"; do
    curl -fsSL --retry 2 --connect-timeout 15 -o "$scratch/$file" "${base%/}/$file" ||
      fail "cannot download ${base%/}/$file"
  done
  (cd "$scratch" && sha256sum --check --status "$asset.sha256") ||
    fail "the download does not match its checksum, so nothing was installed"
  chmod 755 "$scratch/$asset"
  "$scratch/$asset" --version >/dev/null || fail "lm does not run on this machine, so nothing was installed"
  mv -f "$scratch/$asset" "$bin/lm"
  [[ -e $bin/lomarchy || -L $bin/lomarchy ]] || ln -s lm "$bin/lomarchy"
  rm -rf "$scratch"
  trap - EXIT

  if [[ :$PATH: != *":$bin:"* ]]; then
    echo 'Your PATH does not include ~/.local/bin. Add this to ~/.bashrc and open a new terminal:'
    # shellcheck disable=SC2016 # The line is for the user's file.
    echo '  export PATH="$HOME/.local/bin:$PATH"'
  fi

  # Under `curl | bash`, stdin is this script, so lm reads the terminal.
  if { : </dev/tty; } 2>/dev/null; then
    exec "$bin/lm" init "$@" </dev/tty
  elif (($#)); then
    exec "$bin/lm" init "$@" </dev/null
  fi
  echo "Installed. Run lm init in a terminal to connect your config repo."
}

main "$@"
