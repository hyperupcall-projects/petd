# petd

A desktop pet for Linux that keeps an eye on your coding agents. It sits on top
of your windows, tells you when Claude Code or Codex is done or needs you, and
reminds you of things. It is a native Wayland program written in Rust, with no
browser engine inside.

## Requirements

A Wayland desktop with `wlr-layer-shell`: KDE Plasma, Sway, Hyprland, niri and
others. GNOME is not supported.

To build: Rust 1.95 or newer and the `libxkbcommon` development files
(`libxkbcommon-dev` on Debian and Ubuntu).

## Install

```sh
cargo install --path .
petd            # start the pet, or show it if it is hidden
petd settings   # open the settings window
```

In Settings > General you can turn on *Start at login* and *Show in the app
menu*.

**Click** the pet for some love and a menu. **Drag** it anywhere, also to another
screen. Click a speech bubble to dismiss it.

**Right-click** the pet to select a temporary emotion. Available expressions
depend on the active pet. The [browser extension](webextension/README.md) lets
you allow a web page to request the same emotions.

## Integrations

Each one can be turned on and off, and configured, in Settings > Integrations.
The code is in [`src/integrations`](src/integrations).

| Integration   | Default | How it works                                    |
| ------------- | ------- | ----------------------------------------------- |
| Claude Code   | off     | Adds hooks to `~/.claude/settings.json`         |
| Codex         | off     | Adds hooks to `~/.codex/hooks.json`             |
| Notifications | on      | Sends desktop notifications, with optional sound |

```sh
petd integrations enable claude
petd integrations enable codex   # then run /hooks in Codex once to trust them
petd integrations status
```

- petd only ever adds or removes its own hook entries. Turning an integration
  off removes them. A file it cannot understand is left alone.
- The hooks pass on the session id, what happened and the project folder's name.
  Prompts, replies, commands and file contents never leave the hook.
- The hooks contain the path of the `petd` program. If you move it, Settings
  offers to repair them.
- Claude Code reports a turn stopped with Esc only since version 2.1.335. With an
  older version the pet can look busy for up to 11 minutes after you stop a turn.
  After upgrading Claude Code, run `petd integrations enable claude` again.

To hear about any other command: `petd run -- make test`.

## Pets

petd comes with its own pet, Pip. Find more in Settings > Pet Search: browse the
collections of each gallery, or search all of them at once. The globe button opens
a pet's page in your browser. OpenPets has no page per pet, so there it opens the
gallery.

It also works in the terminal:

```sh
petd pets search petdex cat
petd pets install petdex boba
petd pets list
petd pets use petdex--boba
```

| Source       | What it has                                                                    |
| ------------ | ------------------------------------------------------------------------------ |
| `petdex`     | Petdex, a large community gallery, mostly fan art                              |
| `codex-pets` | Codex-Pets.net, community uploads                                              |
| `openpets`   | The OpenPets catalog                                                           |
| `pokepets`   | Codex PokéPets: Pokémon sprites, © Nintendo; personal, non-commercial use only |
| `local`      | Pets in `~/.codex/pets`, such as ones made with `hatch-pet`; terminal only     |

The pets belong to their makers. Check a pet's licence before you redistribute it.

**Installing a pet never installs code.** petd downloads only images and JSON over
HTTPS, and only from the hosts each gallery uses. It never fetches archives or
scripts. Every image is size-limited, decoded to pixels and written again as a new
image, and `pet.json` is generated from scratch, so nothing from the download is
stored as it came. The resulting files are not executable.

## Reminders

```sh
petd remind 10m "Tea is ready"
petd remind 9am "Stand-up" --daily
petd remind 45m "Stretch" --every 45m
petd reminders
```

## Files

| Path                                | Contents                 |
| ----------------------------------- | ------------------------ |
| `~/.config/petd/config.toml`        | Settings                 |
| `~/.local/share/petd/pets`          | Installed pets           |
| `~/.local/state/petd`               | Reminders and position   |
| `~/.cache/petd`                     | Gallery lists and images |
