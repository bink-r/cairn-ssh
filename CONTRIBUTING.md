# Contributing

Reports and changes are welcome. For something large, open an issue first, so that no work is wasted.

## Build and run

You need [rustup](https://rustup.rs) and the Visual Studio 2022 Build Tools with
the C++ workload. rustup installs the pinned toolchain on the first build.

```powershell
cargo run -p cairn-app
```

Run the same checks as CI: formatting, lints, tests, and the rule that
`cairn-core` has no GUI dependency.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\check.ps1
```

Add `-Integration` to also test against a real OpenSSH server. That needs Docker
Desktop to be running. Add `-Keychain` to save, read, and delete a test entry in your own
keychain.

The licenses of the libraries are checked too if you have `cargo-deny`; CI always does. The allowed
ones are in [deny.toml](deny.toml). Known vulnerabilities are looked for every week, apart from the other checks.

The scripts also work in `pwsh` on Linux and macOS. The packages that Linux needs for building are in
[ci.yml](.github/workflows/ci.yml).

## Layout

| Path | Contents |
| --- | --- |
| `crates/cairn-core` | All logic: SSH, host keys, saved hosts, secrets, sessions, files, terminal, keymap, command palette, theme tokens, settings. No GUI types. |
| `crates/cairn-app` | The egui user interface |
| `assets/theme` | Design tokens: colors, type sizes, spacing, radii, motion |
| `assets/keymaps` | The built-in keybinding presets |
| `assets/commands` | The common commands that are suggested from the start |
| `assets/fonts` | Bundled fonts and their licenses |
| `docs` | The guide and the pictures |
| `packaging`, `scripts` | Making, trying, and checking packages |

## Rules for the code

- `cairn-core` has all logic, and no types of the user interface. `cairn-app` has no logic of its own.
- Keybindings come from the `Keymap`, and colors, sizes, and spacing from `assets/theme`. Neither is written in widgets.
- Errors are typed with `thiserror` in core. `anyhow` is only for the edges of the app.
- No `unwrap()` or `expect()` outside tests, and no `unsafe` without a comment that justifies it.
- Public items have a comment, and logic that matters has tests.
- Changes that touch connections, host keys, or secrets have to keep the rules in [SECURITY.md](SECURITY.md).

## Try it against a local server

This starts an OpenSSH server in Docker on 127.0.0.1, port 2222, and prints its
password and host key fingerprint. Both are new on every start.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\dev-sshd.ps1
```

```powershell
powershell -ExecutionPolicy Bypass -File scripts\dev-sshd.ps1 -Stop
```

## Make packages

The packages end up in `target\packages`. First install the tool that collects the license texts,
and [Inno Setup](https://jrsoftware.org/isinfo.php):

```powershell
cargo install cargo-about --version 0.9.3 --locked --features cli
```

```powershell
winget install JRSoftware.InnoSetup
```

Then make the installer and the zip for Windows:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

The installer is for one user and needs no administrator rights. Removing Cairn leaves your saved
hosts, settings, and passwords alone.

`scripts/package-linux.sh` makes a `.deb` and a `.tar.gz` on Ubuntu 22.04, for that version and
newer, and `scripts/package-macos.sh` makes a disk image on macOS. Both need the license texts, from
`scripts/licenses.ps1`, first. The packages are not signed.

`scripts\try-windows.ps1`, `scripts/try-linux.sh`, and `scripts/try-macos.sh` install or open a package, start
Cairn, and take a picture of it.

## Make a release

1. Set the version in [Cargo.toml](Cargo.toml), run `cargo check` so that `Cargo.lock` follows, and commit both.
2. Push the commit, and then a tag with that version:

   ```powershell
   git tag v0.1.0
   ```

   ```powershell
   git push origin v0.1.0
   ```

3. GitHub makes all packages, tries them, and puts them in a **draft** under "Releases". The pictures of the window are
   at the end of the page of the run, under "Artifacts".
4. Look at the draft, and publish it if it is good.

A tag such as `v0.1.0-trial.1` does the same for a trial. Delete the draft and the tag afterwards.

## License of your work

Unless you say otherwise, what you contribute is available under both the MIT license and the Apache License 2.0,
without other conditions.
