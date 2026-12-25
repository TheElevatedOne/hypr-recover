# hypr-recover

![Static Badge](https://img.shields.io/badge/CLAUDE-VIBECODED?style=for-the-badge&logo=claude&label=VIBECODED&labelColor=%23333333&color=%23de7356) [![AUR Version](https://img.shields.io/aur/version/hypr-recover-bin?style=for-the-badge&logo=archlinux&label=hypr-recover-bin)](https://aur.archlinux.org/packages/hypr-recover-bin) [![AUR Version](https://img.shields.io/aur/version/hypr-recover-git?style=for-the-badge&logo=archlinux&label=hypr-recover-git)](https://aur.archlinux.org/packages/hypr-recover-git)

Brings Hyprland back from safe mode after a crash and starts the apps again that went down, without a logout. It is a systemd user service and a command.

```sh
systemctl --user enable --now hypr-recover   # from now on, by itself
hypr-recover                                 # or by hand, once
```

After a crash `start-hyprland` starts Hyprland again in safe mode: a bare config, every window gone and a dialog that waits for you. The service answers that dialog, so your own config is back less than a second after Hyprland is.

## How it works

1. **Notice**: the service listens to Hyprland's event socket. When that ends, it waits for the next Hyprland and looks whether it runs in safe mode.
2. **Check**: Hyprland's own Lua checks the syntax of your `hyprland.lua` and of the modules it requires, without running them. With a mistake in there safe mode stays on, because it at least has key bindings.
3. **Recover**: it presses "Load config" in the Safe Mode dialog. If that dialog is already closed, it makes the safe mode config load yours and reloads Hyprland.
4. **Apps**: 5 seconds later it starts the apps that were open before the crash and are not running yet, each on the workspace it was on.
5. **Give up**: after 5 failures in a row it stops, leaves Hyprland in safe mode and sends a notification with the reason. A failure is an attempt that did not work, or another crash within 5 minutes. After such a second crash the apps stay closed, since one of them may be the cause.

It tries again after the next normal login, or once you got Hyprland out of safe mode yourself, with `hypr-recover` or the button in the dialog.

### Apps that crash on their own

An app that crashes while Hyprland keeps running is started again too, on its workspace. After 5 failures in a row it stays closed and you get a notification. The app has to have been running for 5 minutes, or have been started by hypr-recover, so a program you are testing is left alone. Closing an app, `kill` and the out-of-memory killer do not count as a crash.

`hypr-recover status` lists the open apps this applies to: everything with a window and a desktop entry. Not among them are:

- windows without a desktop entry, such as most games
- programs that run in a terminal
- apps without a window, for example in the tray
- your own build in your home directory of an app that is installed elsewhere
- what you put into `exclude`

An app gets its window back, not its contents. Firefox restores its tabs by itself.

## Requirements

- Hyprland with a Lua config, started by `start-hyprland` (a uwsm session does that). Tested with v0.57.0-535-gf8f942563.
- `hyprland-dialog` from hyprland-guiutils. Without it, safe mode itself crashes.
- systemd, and Linux 6.15 for apps that crash on their own.
- `notify-send` for the notification. Without it Hyprland draws the text itself.

## Install

| Package | Install | Builds from |
| --- | --- | --- |
| [`hypr-recover-bin`](https://aur.archlinux.org/packages/hypr-recover-bin) | `paru -S hypr-recover-bin` | Release binary |
| [`hypr-recover-git`](https://aur.archlinux.org/packages/hypr-recover-git) | `paru -S hypr-recover-git` | `main` branch |

Then start the service, once and for every login:

```sh
systemctl --user enable --now hypr-recover
```

### Release tarball

Download `hypr-recover-<version>-linux-x86_64.tar.gz` from the [releases page](https://github.com/TheElevatedOne/hypr-recover/releases). It is laid out like `/usr`: the binary, the systemd unit and the completions.

### Building

Needs Rust 1.89 or newer.

```sh
make
sudo make install
```

That installs to `/usr/local`. Set `PREFIX`, `UNITDIR` and `DESTDIR` to change the place.

## Usage

| Command | Description |
| --- | --- |
| `hypr-recover` | Load the normal config into the Hyprland that came back in safe mode |
| `hypr-recover status` | How Hyprland runs, failures in a row, the service and the apps that would be started again |
| `hypr-recover daemon` | What the service runs |
| `hypr-recover completions <shell>` | Print a completion script |

`hypr-recover` ends with status 1 if nothing is in safe mode, if it did not work, or if Hyprland finds mistakes in the config it loaded.

The service writes what it does to the journal:

```sh
journalctl --user -u hypr-recover
```

## Your autostart

Hyprland does not send `hyprland.start` after a recovery, only `config.reloaded`. So whatever your config starts at login does not start again by itself. [autostart.lua](data/autostart.lua) runs it once after every recovery too: copy it into your config and put your programs into its `autostart` function. hypr-recover waits for these apps and starts none of them twice.

## Configuration

`~/.config/hypr-recover/config.toml` is optional, and hypr-recover does not create it. [config.example.toml](data/config.example.toml) has all keys. Restart the service after a change.

| Key | Default | Description |
| --- | --- | --- |
| `attempts` | `5` | Failures in a row before giving up, for Hyprland and for each app |
| `stable_secs` | `300` | Seconds Hyprland or an app has to stay up to count as recovered |
| `restart_apps` | `true` | Start apps again |
| `exclude` | `[]` | Apps to leave alone, by the names in `hypr-recover status` |

## Good to know

- A session that was locked when Hyprland crashed stays locked. hypr-recover never unlocks it.
- After a recovery without the dialog, Hyprland still calls itself in safe mode until the next login and reads your config through a file in its runtime directory. Your config works as usual.
- Firefox may leave its own crash reporter open after a crash. That is a window of its own and can be closed.
- Not tested: several monitors, and other Hyprland versions.

## Tests

```sh
make test          # unit tests
make test-nested   # crashes a throwaway Hyprland again and again, about a minute
```

The second one runs Hyprland in a `kwin_wayland` without a screen, with its own home, so your session is not touched. It needs a graphics card, so CI only runs the unit tests. [tests/nested.sh](tests/nested.sh) lists what it needs.

## License

[GPL-3.0-or-later](LICENSE)
