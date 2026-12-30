# pulse_app

The PulseReader window. It draws the screens with `pulse_design` and gets everything on them from `pulse_engine`.

## Run it

From this folder:

```sh
cargo run
scripts/run-mac.sh
```

The second command builds the same program and opens it as `PulseReader.app`, with its icon in the Dock.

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

The other crates, `pulse_design` among them, come from GitHub. Inside the PulseReader folder, `.cargo/config.toml` swaps in the folders on this computer. `assets/pulsereader.icns` is the Dock icon.
