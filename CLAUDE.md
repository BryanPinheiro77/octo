# Contributing to Octo

## CLI parity

Everything the desktop app and the phone can do must also be reachable from the CLI (`octo ...`), with `--json` output.

- A new app or phone feature goes through a `PhoneMsg` (or a function of the core crate) and gets a CLI command in `src/commands.rs` or `src/commands/`.
- `src/commands/parity.rs` maps every `PhoneMsg` variant to its CLI command and fails when a variant has no command or the command does not parse.
- `desktop/src/parity.rs` classifies every Tauri command registered in `desktop/src/link.rs` and fails when one is not classified.
- Allowed exceptions, each with a one-line reason in the table: the phone connection itself (`Sync`, `Device`), the terminal stream covered by `attach` and `send`, and pure UI drawing (the island window, Kai the mascot, themes, voice dictation, native alert toasts, window, tray and icon chrome, terminal painting).
- Anything else that is missing from the CLI is marked pending with the Linear card that will close it. Never add a new pending entry to ship a feature without its command.
