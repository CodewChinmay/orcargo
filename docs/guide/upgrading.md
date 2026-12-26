# Upgrade Orcargo

Use the release installer to check for updates and approve a binary replacement
in the terminal. Set `ORCARGO_FOLDER` to the directory containing the installed
binary. For a Homebrew installation, use `brew upgrade faridlab/tap/orcargo`.

```sh
curl -fL https://raw.githubusercontent.com/faridlab/orcargo/main/scripts/install.sh -o orcargo-install.sh
export ORCARGO_FOLDER="$HOME/.local/bin"
sh ./orcargo-install.sh --check
sh ./orcargo-install.sh --upgrade
```

`--check` reports the installed version and the latest published stable release.
`--upgrade` downloads that exact release, verifies its checksum and version, and
asks you to type `yes` before replacing the binary. It only applies a newer
version. A panel already running picks up the new binary the next time it starts.

## Scheduled checks on macOS

Save the installer at a stable path and create a LaunchAgent such as
`~/Library/LaunchAgents/io.github.faridlab.orcargo.release-check.plist`. Replace
`/Users/example` and the installer and binary paths with paths for your account.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"
  "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>io.github.faridlab.orcargo.release-check</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>/Users/example/.local/bin/orcargo-install.sh</string>
    <string>--check</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>ORCARGO_FOLDER</key><string>/Users/example/.local/bin</string>
  </dict>
  <key>StartInterval</key><integer>86400</integer>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key><string>/Users/example/Library/Logs/orcargo-release-check.log</string>
  <key>StandardErrorPath</key><string>/Users/example/Library/Logs/orcargo-release-check.log</string>
</dict>
</plist>
```

```sh
launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/io.github.faridlab.orcargo.release-check.plist"
```

Read the log to see whether a newer release is available. Run the upgrade in
your terminal when you are ready to approve it.
