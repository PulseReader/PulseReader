# pulse_app

The PulseReader window. It draws the screens with `pulse_design` and gets everything on them from `pulse_engine`.

## Install

PulseReader needs macOS 12 or later, on Apple silicon or Intel.

| How | What to do |
|---|---|
| Installer | Download [PulseReader-macos.pkg](https://github.com/PulseReader/pulse_app/releases/latest/download/PulseReader-macos.pkg) and open it. It puts PulseReader in Applications. |
| Disk image | Download [PulseReader-macos.dmg](https://github.com/PulseReader/pulse_app/releases/latest/download/PulseReader-macos.dmg), open it and drag PulseReader to Applications. |
| Homebrew | `brew install --cask pulsereader/tap/pulsereader` |

The builds aren't notarized by Apple yet, so macOS stops the installer or the app the first time you open it. Go to System Settings > Privacy & Security and choose Open Anyway. After an update, macOS may ask again before PulseReader reads a saved password.

To update, run `brew upgrade --cask pulsereader`, or install the newer download over the old one.

## Run it from source

From this folder:

```sh
cargo run
scripts/run-mac.sh
```

The second command builds the same program and opens it as `PulseReader.app`, with its icon in the Dock.

## Make a release

Set the version in `Cargo.toml`, commit, push, then push a tag that matches, such as `v0.1.0`. `release/publish.sh` in the PulseReader folder does this for the app, the terminal app and the MCP server, and updates Homebrew. The workflow in `.github/workflows/release.yml` builds for Apple silicon and Intel and attaches the installer and the disk image to a GitHub release.

To build the same two files on this Mac, into `dist/`:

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

| What | macOS |
|---|---|
| Projects, sources and settings | the database `pulse_settings` opens |
| Passwords and passphrases | Keychain, through `pulse_ssh` |
| Diagnostic log | `~/Library/Logs/PulseReader/engine.log` |

## In this folder

| File | Holds |
|---|---|
| `main.rs` | The window, the menu actions and starting the engine |
| `model.rs` | What the screens share: the workspace and the open session |
| `home.rs` | Your sources |
| `add.rs` | Add source, and picking files on a server or in a folder |
| `viewer.rs` | The log viewer |
| `settings.rs` | Project settings, formats and levels |
| `question.rs` | The questions a server asks |
| `convert.rs` | Turning engine values into what the components draw |
| `scripts/bundle.sh` | Makes `PulseReader.app` around the built program |
| `package.sh` | Builds the installer and the disk image |

The other crates, `pulse_design` among them, come from GitHub. Inside the PulseReader folder, `.cargo/config.toml` swaps in the folders on this computer. `assets/pulsereader.icns` is the Dock icon.
