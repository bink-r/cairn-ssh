**Please update: Cairn 0.1.0 could remember a password.** If you typed a password in `psql` as an administrator, such as
`ALTER USER bob PASSWORD '...'`, or on a command line that Cairn did not recognize, such as `redis-cli -a ...`, it could end up in the
remembered commands of that server and be suggested later. For saved hosts they are in a file on your computer, encrypted with a
key in your keychain. They were never sent anywhere. This version recognizes many more of them, and removes those from the
file the next time you connect to that server. No filter finds everything: "Forget commands" in the menu of a host removes all.

- A file that you replace on a server keeps its owner and group, or the transfer tells you that it could not.
- nano and other programs that fill the screen now get Ctrl+K. Ctrl+Shift+P opens the command palette everywhere, and in the
  preset `linux-terminal` it takes the place of Ctrl+K.
- fish is no longer started by itself. If you want that, turn it on under "Commands" in Settings.
- A slow server that allows only one session no longer refuses the shell.

| System | File |
| --- | --- |
| Windows 10 and 11 | `-windows-x64-setup.exe`, or the `.zip` to use Cairn without installing it |
| macOS 11 and newer, Apple and Intel | `-macos-universal.dmg` |
| Ubuntu 22.04, Debian 12, and newer | `-linux-x64.deb` |
| Other Linux systems with glibc 2.35 or newer | `-linux-x64.tar.gz` |

The packages are not signed, so Windows and macOS warn at the first start. The
[README](https://github.com/bink-r/cairn-ssh#install) explains what to do then, and how to check a file against
`SHA256SUMS.txt`.
