# Changelog

## 0.1.0

First release.

- A systemd user service that notices when Hyprland came back in safe mode after a crash and loads your own config
  again, without a logout.
- It starts the apps again that went down with Hyprland, on the workspaces they were on, and apps that crash on
  their own.
- After 5 failures in a row it stops and sends a notification with the reason, for Hyprland and for each app.
- `hypr-recover` does the recovery by hand, `hypr-recover status` shows what the service knows and which apps it
  would start again.
- Completions for bash, zsh and fish.
