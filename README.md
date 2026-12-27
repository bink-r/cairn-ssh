<p align="center">
  <img src="assets/logo/icon-128.png" width="96" alt="">
</p>

<h1 align="center">Cairn</h1>

<p align="center">
  The quiet SSH client for Windows, macOS, and Linux.<br>
  Tabs, saved hosts, and your files in one calm window. Native, in Rust.
</p>

<p align="center">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="docs/images/terminal-light.png">
    <img src="docs/images/film.webp" width="860" alt="Stones stack up on a still lake. Cairn opens in 0.4 seconds, finishes a command, shows a mistyped one in red, opens a terminal on your own computer, and turns dark as night falls.">
  </picture>
</p>

<p align="center"><a href="#the-film">Watch the film with sound</a></p>

> [!NOTE]
> Cairn is new, and so far it has only been used by hand on Windows 11 and CachyOS. The tests also pass on other Linux
> systems and macOS, but nobody has worked with it there yet. Reports are welcome.

## Quiet by design

- **Ready in 0.4 seconds**, from the click to the first picture.
- **0% CPU at rest.** When nothing happens, nothing runs.
- **No account, no telemetry, no ads.** Cairn only talks to the servers that you choose.
- **A small download.** The Windows installer is about 7 MB.

<sub>Measured with version 0.1.0 on a Windows 11 desktop: the median of 20 starts was 364 ms, and the open window without
connections used no measurable processor time in 15 seconds. Other computers give other numbers.</sub>

## The film

Eighty seconds, with sound. It starts loud, on purpose.

https://github.com/user-attachments/assets/bc7b486f-4c6c-4599-909a-878c90a5e156

## What it does

- **Saved hosts.** Click a server to open it. If you save a password, it goes to the keychain of your system,
  never to a file.
- **Tabs.** Every connection has its own tab, and a mark shows when one needs you or has new output.
- **Files.** See the files on the server below the terminal. Drop files on it to upload them, and copy whole folders.
- **Suggested commands.** Cairn finishes what you type with what you ran before on that server, and shows names that the
  server does not know in red. It works in bash and zsh, with nothing to install on the server. If you like, Cairn
  starts the shell fish where a server has it.
- **Local terminal.** One click opens PowerShell, or your own shell on macOS and Linux, in a tab next to your servers.
- **Command palette.** Ctrl+Shift+P finds a host, an open tab, or an action. Ctrl+K does too on Windows, and Cmd+K on a Mac.
- **Connecting again.** If the connection to a saved host is lost, Cairn tries again for about ten minutes, and the
  text stays.
- **Your keys.** Four sets of keybindings, and an editor to make your own.
- **Light and dark**, or the same as your system.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/terminal-dark.png">
    <img src="docs/images/terminal-light.png" width="860" alt="A terminal on a server, with the files of that server below it">
  </picture>
</p>

<p align="center">
  <img src="docs/images/hosts.png" width="425" alt="Saved hosts as cards">
  <img src="docs/images/palette.png" width="425" alt="The command palette with hosts, tabs, and actions">
</p>

## Install

Download a package from [Releases](https://github.com/bink-r/cairn-ssh/releases).

| System | File | How |
| --- | --- | --- |
| Windows 10 and 11 | `-windows-x64-setup.exe` | Start it. No administrator rights are needed |
| Windows, without installing | `-windows-x64.zip` | Unpack it and start `cairn.exe` |
| macOS 11 and newer | `-macos-universal.dmg` | Open it and drag Cairn to Applications |
| Ubuntu 22.04, Debian 12, and newer | `-linux-x64.deb` | `sudo apt install ./cairn-*.deb` |
| Other Linux systems, glibc 2.35 or newer | `-linux-x64.tar.gz` | Unpack it and start `bin/cairn` |

The packages are not signed, so the system does not know who made them and warns at the first start.
First check that the file is the one from the release. On Windows, compare this with the line in
`SHA256SUMS.txt`:

```powershell
Get-FileHash .\cairn-0.1.1-windows-x64-setup.exe
```

On macOS use `shasum -a 256 <file>`, and on Linux `sha256sum <file>`. If they are the same:

- **Windows** says "Windows protected your PC". Choose "More info" and then "Run anyway".
- **macOS** says that it cannot check Cairn. Close the message, open System Settings, "Privacy & Security",
  and choose "Open Anyway" next to Cairn.

If they are not the same, do not start the file.

## Security

<p align="center">
  <img src="docs/images/host-key.png" width="640" alt="Cairn asks whether the fingerprint of a new server is right">
</p>

- Cairn never accepts a host key by itself. A changed key gives a warning with both fingerprints.
- Nothing about you is sent before you accept the key of the server.
- Programs on the server cannot read or change your clipboard.
- Remembered commands are encrypted, for each server apart. Passwords that you type are never part of them.
- SHA-1 signatures, and the ciphers CBC and 3DES, are not supported.

The code has had no independent security review. Found a problem? See [SECURITY.md](SECURITY.md).

## Not there yet

Logins with a second step, such as a code from your phone, SSH agent, jump hosts, port forwarding, host certificates, signed
packages, and automatic updates.

## More

- [Using Cairn](docs/guide.md): tabs, a local terminal, suggested commands, files, passwords, host keys, settings, and your own keybindings
- [Contributing](CONTRIBUTING.md): building, testing, and making packages

The name comes from the stacks of stones that mark a path. Cairn has nothing to do with other projects of that name.

## License

Cairn is available under the [MIT license](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), whichever you
choose. The fonts have [their own license](assets/fonts/README.md). Every package holds the license texts of all
libraries.

<sub>Made with help from [Claude](https://claude.com/claude-code).</sub>
