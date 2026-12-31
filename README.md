<p align="center">
  <img src="docs/logo.svg" alt="PulseReader logo" width="96">
</p>

<h1 align="center">PulseReader</h1>

<p align="center">Read, search and follow log files, on your Mac, on a server over SSH or in cloud storage.</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/viewer-dark.png">
    <img src="docs/viewer.png" alt="The log viewer: a search for timeout across three logs, a timeline with errors in red, and the chosen line's fields" width="100%">
  </picture>
</p>

This repository is the PulseReader window. It draws the screens with [`pulse_design`](https://github.com/PulseReader/design) and gets everything on them from [`pulse_engine`](https://github.com/PulseReader/pulse_engine). There is also a [terminal app](https://github.com/PulseReader/pulse_tui) and an [MCP server](https://github.com/PulseReader/pulse_mcp) for AI assistants. The screenshots show made-up logs.

## What it does

- Opens files or whole folders. Rotated files such as `app.log` and `app.log.1` are read as one log, and `.gz`, `.bz2`, `.xz`, `.zst` and `.lz4` files open as they are.
- Reads JSON lines, syslog, logfmt, console and access logs, or a pattern of your own.
- Searches by text, regular expression or field, such as `status>=500`, and narrows by level and time.
- Follows new lines as they're written.
- Reads logs on a server over SSH, signing in with your agent, a key file or a password. Passwords are kept in the Keychain.
- Reads logs straight from S3 and compatible stores, Google Cloud Storage and Azure Blob Storage, with this computer's sign-in or a key kept in the Keychain. Nothing there is changed.
- Shows the folders on a server or in a bucket, so you can open them and pick logs from several at once.
- Groups logs into projects, in a light or a dark theme.

| Your sources | Connect to a server | Open a bucket |
| --- | --- | --- |
| <img src="docs/sources.png" alt="Logs on this computer and on a server, grouped into projects"> | <img src="docs/ssh.png" alt="The form for connecting to a server over SSH"> | <img src="docs/cloud.png" alt="The form for opening logs in cloud storage"> |

## Install

### macOS

PulseReader needs macOS 12 or later, on Apple silicon or Intel.

| How | What to do |
|---|---|
| Installer | Download [PulseReader-macos.pkg](https://github.com/PulseReader/PulseReader/releases/latest/download/PulseReader-macos.pkg) and open it. It puts PulseReader in Applications. |
| Disk image | Download [PulseReader-macos.dmg](https://github.com/PulseReader/PulseReader/releases/latest/download/PulseReader-macos.dmg), open it and drag PulseReader to Applications. |
| Homebrew | `brew install --cask pulsereader/tap/pulsereader` |

The builds aren't notarized by Apple yet, so macOS stops the installer or the app the first time you open it. Go to System Settings > Privacy & Security and choose Open Anyway. After an update, macOS may ask again before PulseReader reads a saved password.

To update, run `brew upgrade --cask pulsereader`, or install the newer download over the old one.

### Linux

PulseReader needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 or later), on x86_64 or arm64.

| How | What to do |
|---|---|
| Debian or Ubuntu | Download [the x86_64 package](https://github.com/PulseReader/PulseReader/releases/latest/download/PulseReader-linux-x86_64.deb) or [the arm64 package](https://github.com/PulseReader/PulseReader/releases/latest/download/PulseReader-linux-aarch64.deb), then run `sudo apt install ./PulseReader-linux-x86_64.deb`. |
| Other distributions | Download [the x86_64 archive](https://github.com/PulseReader/PulseReader/releases/latest/download/PulseReader-linux-x86_64.tar.gz) or [the arm64 archive](https://github.com/PulseReader/PulseReader/releases/latest/download/PulseReader-linux-aarch64.tar.gz), unpack it and run `PulseReader/install.sh`. It installs into `~/.local`. |

It needs a Vulkan driver, and a keyring such as GNOME Keyring or KWallet to save passwords. On GNOME it runs through XWayland, so that the window has a title bar.

## Run it from source

From this folder:

```sh
cargo run
scripts/run-mac.sh
```

The second command builds the same program and opens it as `PulseReader.app`, with its icon in the Dock.

## Make a release

Set the version in `Cargo.toml`, commit, push, then push a tag that matches, such as `v0.1.0`. `release/publish.sh` in the PulseReader folder does this for the app, the terminal app and the MCP server, and updates Homebrew. The workflow in `.github/workflows/release.yml` builds for Apple silicon and Intel and for Linux on x86_64 and arm64, and attaches the files to a GitHub release.

To build the release files for the system you are on, into `dist/` (the installer and disk image on a Mac, the `.deb` and `.tar.gz` on Linux):

```sh
bash package.sh
```

To sign and notarize, you need an Apple Developer account. On this Mac, set `SIGN_IDENTITY`, `INSTALLER_IDENTITY` and `NOTARY_PROFILE` (a profile saved with `xcrun notarytool store-credentials`). For GitHub builds, add these repository secrets:

| Secret | Holds |
|---|---|
| `MACOS_CERTIFICATES` | A `.p12` file with the Developer ID Application and Developer ID Installer certificates, in base64 |
| `MACOS_CERTIFICATES_PASSWORD` | The password of that file |
| `APPLE_ID` | The Apple account's email |
| `APPLE_TEAM_ID` | The team ID |
| `APPLE_APP_PASSWORD` | An app-specific password for the account |

## Where it keeps things

| What | macOS | Linux |
|---|---|---|
| Projects, sources and settings | the database `pulse_settings` opens | the same |
| Passwords and passphrases | Keychain, through `pulse_ssh` | the desktop's keyring, through `pulse_ssh` |
| Cloud access keys | Keychain, through `pulse_cloud` | the desktop's keyring, through `pulse_cloud` |
| Diagnostic log | `~/Library/Logs/PulseReader/engine.log` | `~/.local/state/pulsereader/engine.log` |

## In this folder

| File | Holds |
|---|---|
| `main.rs` | The window, the menu actions and starting the engine |
| `model.rs` | What the screens share: the workspace and the open session |
| `home.rs` | Your sources |
| `add.rs` | Add source, and picking files on a server, in a bucket or in a folder |
| `add/cloud.rs` | The form for cloud storage |
| `add/folders.rs` | The folders on the choose logs page, and the logs picked across them |
| `viewer.rs` | The log viewer |
| `settings.rs` | Project settings, formats and levels |
| `question.rs` | The questions a server asks |
| `convert.rs` | Turning engine values into what the components draw |
| `scripts/bundle.sh` | Makes `PulseReader.app` around the built program |
| `package.sh` | Builds the installer and the disk image |

The other crates, `pulse_design` among them, come from GitHub. Inside the PulseReader folder, `.cargo/config.toml` swaps in the folders on this computer. `assets/pulsereader.icns` is the Dock icon.
