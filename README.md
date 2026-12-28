# lomarchy

One tool, `lm`, that keeps your whole [Omarchy](https://omarchy.org) setup in a git repo of your own and brings it back on any machine.

```bash
curl -fsSL https://raw.githubusercontent.com/lovrozagar/lomarchy/main/install.sh | bash
```

It asks for a link to your config repo. If you have none, press Enter and it makes one from the machine you are on. Any git host works, private repos too. Before it changes anything, it shows the plan and asks.

## What it does

```
lm status           what differs between this machine and your repo
lm save             this machine -> your repo, committed and pushed
lm apply            your repo -> this machine
lm clean            free disk space: deletes what is safe, asks about the rest
lm torrent          search, download and play torrents
lm scene start work your own setups: VPN, apps on the right workspace, scripts
lm --help           everything else
```

**One config file.** `lomarchy.jsonc` in your repo says what to track: files, root-owned files, package choices, git repos, app installers, encrypted files and settings per machine. Your editor completes and checks it through [the schema](schema/v1.json), and `lm config` reads and changes it. See [an example](examples/lomarchy.jsonc).

**Your files stay normal files.** `lm` copies them exactly, so `~/.config/hypr` works as always. What it can find out by itself, such as installed packages, enabled services and the theme, `lm save` writes to `state/`.

**It knows who changed what.** `lm` remembers the last sync. `save` records only what changed on this machine, and `apply` asks before it replaces a file you edited. Every file it replaces is backed up first, and `lm backup restore` brings it back.

**Secrets are encrypted.** SSH keys and VPN profiles go into the repo encrypted with [age](https://age-encryption.org), behind one passphrase. Saving never asks for it; a new machine asks once. A save that contains something that looks like a password or key is stopped.

## Cleaning

`lm clean` sorts everything it finds into three groups and explains each choice:

- **Goes**: it can be made or downloaded again, nothing uses it, and it is old enough.
- **Your call**: anything uncertain. `lm` asks step by step, "Review 3 of 8", and you press y or n.
- **Stays**: in use, recent, or not replaceable.

Nothing is deleted before you confirm. `lm clean run` skips the questions and deletes only the first group. What counts, how old is old, and your own rules are set under `clean` in the config.

## Your own scripts as commands

Add a line to the top of any script in the folders under `commands.paths`:

```bash
# lm: network vpn up | up | <profile> | Connect a VPN profile
```

`lm network vpn up work` then runs that script with `up work`. The command shows up in `lm --help`, in `lm commands --json` and in shell completions. That makes `lm` the one place to look, for you and for coding agents.

## Scenes

A scene is an executable in your config repo that is called with `start` or `stop`. `lm window open` puts an app on a workspace and waits for its window:

```bash
#!/bin/bash
case $1 in
  start)
    lm network vpn up work
    lm window open "Visual Studio Code" --workspace 2
    ;;
  stop) lm network vpn down ;;
esac
```

`lm scene add work` creates and registers one; `--from-desktop` fills in the windows you have open now.

## Developing

`cargo test --workspace` runs everything on throwaway folders with fake system programs; it never touches your setup. `test/vm` installs Omarchy in a virtual machine and serves `lm` and a config repo to it: `./setup.sh`, `./run.sh`, then `./serve.sh <config repo>`.

MIT licensed. The torrent part grew out of an MIT-licensed terminal client; see [its notice](crates/lm-torrent/LICENSE-piratebay).
