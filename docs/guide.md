# Using Cairn

## What Cairn supports

- Login with a password, or with an ed25519, ECDSA, or RSA key file in OpenSSH or PEM
  format, with or without a passphrase.
- Servers that only offer SHA-1 signatures (`ssh-rsa`) are refused.
- Programs on the server cannot read or change your clipboard.
- The mouse selects text. Programs that ask for it, such as `vim` with `set mouse=a`, get the
  mouse instead; hold Shift to select and scroll in Cairn as usual.
- Pasting several lines asks first if the program on the server does not mark pasted
  text (bracketed paste), because each line would then run at once.

## Tabs and the command palette

Every connection has its own tab. These are the keys in the `windows` and `linux-terminal`
presets; Settings shows those of the preset you use.

| Keys | Action |
| --- | --- |
| Ctrl+Shift+T | New tab: choose a host |
| Ctrl+Shift+W | Close the tab, which ends its session |
| Ctrl+Tab, Ctrl+Shift+Tab | Next and previous tab |
| Ctrl+Shift+N | Open a terminal on your own computer |
| Ctrl+Shift+F | Show or hide the files on the server |
| Ctrl+Shift+P, or Ctrl+K in `windows` | Command palette: find an action, a tab, or a host. Programs that fill the screen, such as nano, get Ctrl+K themselves |
| Right or End, Alt+Right | Take a suggested command, or one word of it |

- A mark on a tab tells that it is connecting (ring), needs an answer (question mark), has new
  output (dot), copies files (arrows), or has ended (dash).
- Cairn never switches tabs by itself, and only the tab you look at asks for a password or
  about a host key. What you type cannot end up at another server.
- Clicking a host that is already open shows its tab. "Connect in new tab" in its menu opens
  another session.
- Closing the window asks first while shells are running or files are being copied. Closing a
  single tab only asks while files are being copied.
- Each tab keeps 10,000 lines of history, which takes up to about 50 MB with 200 columns.

## A terminal on your own computer

"Local terminal" in the sidebar opens a shell on your own computer in a new tab, in your home folder: PowerShell 7 on Windows if
you have it, and otherwise the PowerShell that comes with Windows. On macOS and Linux it is your own shell. It has your own
rights, never more.

- After `exit`, "Open again" starts a new shell in the same tab.
- Cairn does not suggest, mark, or remember commands there. PowerShell suggests commands itself.
- A server can never open such a tab, or type into one.

## Suggested commands

While you type at the prompt, the rest of a command that you ran before appears in gray. Right arrow or End takes
all of it, and Alt+Right one word. It is only typed: Enter is always yours. Cairn also knows a few hundred common
commands from the start, and suggests those that the server has.

The name of a command that the server does not have is red and underlined once you have finished the word. Cairn does not know
your own aliases, until you have used one. A wrong option or file name is not marked, because only the server knows.

- **For each server apart.** What you ran on one is never suggested on another. "Connect without saving"
  remembers until the tab closes.
- **Encrypted.** The files are in `commands` in Cairn's configuration directory, and their key is in the keychain. Without a
  keychain Cairn remembers only until it closes.
- **Not remembered:** what you type without seeing it, such as a password, answers to a question, what begins with a
  space, what is typed inside a database program such as `psql`, and what seems to hold a secret, such as `TOKEN=...` or
  `mysql -pSecret`. Cairn cannot recognize every secret. Begin a command with a space if nobody may keep it.
- **Forgetting:** "Forget commands" in the menu of a host, or "Forget all commands" in Settings.
- **How it knows:** Cairn reads the line from the screen, and after the login it asks the server once which programs are
  there. That does not go through your shell. Nothing is installed or changed on the server.

If a server has the shell **fish**, Cairn can start it in place of your own shell: turn on "Start fish if the server has it" in
Settings. Then fish does all this in its own way, but without the aliases of your own shell.
Your login shell stays what it is. Every part can be turned off under "Commands" in Settings.

## Connecting again

If the connection to a saved host is lost, Cairn connects again by itself for about ten
minutes. The text stays, with "Connected again" between old and new. "Connect now" does not wait,
and "Stop" ends it.

- The host key is checked again every time, and a changed key is a question as always.
- Cairn asks for the password if it is not in the keychain. It does not remember one that you typed.
- Nothing that you typed in between is sent, and transfers do not start again.
- After `exit`, or for a server that is not saved, "Connect again" starts a new shell in the same
  tab.

## Appearance

Under "Appearance" in Settings you choose the theme: "System" follows your computer, and "Dark"
and "Light" stay as they are. Without "Animations" nothing moves that need not move, and the light
that follows the pointer in the dark theme is off.

The window has no title bar. Drag it by the empty part next to the tabs or by the logo, double-click
there to maximize it, and drag its edges to resize it.

## Files

"Files" above the terminal shows the files on the server (SFTP). It uses the connection of the
shell, so there is no second login.

- **Upload:** drop files or folders on the list, or choose "Upload". On Linux with Wayland,
  dropping does not work.
- **Download:** select files or folders, choose "Download", and then a folder on your computer.
- **Copying** goes on while you type or look at another tab. If the shell ends, the connection
  stays until everything is copied.
- **Nothing is replaced** unless you say so. A file gets its real name only when it is complete,
  so there is never half a file under it. If something goes wrong, Cairn removes the temporary
  file, or tells you where it is.
- **A replaced file** keeps its permissions, owner, and group. Usually only root may keep the owner of somebody else's file. If the
  server does not allow it, the file is yours afterwards, and the transfer says so.
- **Links** inside a folder are not followed, and are listed at the end.
- **Names** that your system cannot use are never used as they are. Cairn suggests another one.
- **Deleting** only works for files and empty folders, and asks first. There is no way back.

Cairn never opens downloaded files, and they never get the right to be executed.

## Saved hosts and passwords

Saved hosts are in `hosts.toml` in Cairn's configuration directory. That file never holds a
password. If you want Cairn to remember one, tick "Save in the keychain" when it
asks. It is then kept by the operating system:

| System | Place |
| --- | --- |
| Windows | Credential Manager, only on this computer |
| macOS | Login keychain |
| Linux | Secret Service, for example GNOME Keyring or KWallet |

- A password is saved only after a login with it has succeeded.
- It belongs to one address, port, and user. If you change one of them, also by editing the
  file, Cairn asks again and never sends the old password to the other server.
- Deleting a host in Cairn also deletes its password. If you remove it from the file by hand,
  delete the entry in the keychain yourself.
- Without a keychain Cairn asks every time. It never falls back to a file.

To forget a password but keep the host, choose "Edit" and then "Forget".

## Host keys

A host key proves that you reach the right server. Cairn never accepts one by
itself:

- **New server:** Cairn shows the fingerprint and asks. You can connect once, or save
  the key so that Cairn does not ask again.
- **Changed key:** Cairn warns you and shows the old and the new fingerprint. It only
  continues if you confirm that you checked the new one.
- **Revoked key:** Cairn refuses to connect.

Saved keys are in `known_hosts` in Cairn's configuration directory, in the format of
OpenSSH. Cairn also reads `.ssh\known_hosts` in your home directory, so servers that you
already trust there are known, but it never changes that file. If both have keys for
a server, only Cairn's own count, except that a key marked `@revoked` in either file is
always refused. Host certificates (`@cert-authority`) are not supported.

To forget a server, choose "Remove" under "Trusted servers" in Settings.

## Configuration

Settings are in `settings.toml`, saved hosts in `hosts.toml`, saved host keys in
`known_hosts`, remembered commands in `commands`, the place of the last crash in `crash.txt`, and custom presets in `keymaps\*.toml`, all in:

| System | Directory |
| --- | --- |
| Windows | `%APPDATA%\Cairn\config` |
| macOS | `~/Library/Application Support/Cairn` |
| Linux | `~/.config/cairn` |

Set `CAIRN_CONFIG_DIR` to use another directory.

## Custom keybinding presets

In Settings, choose "Make a copy" and change the keys of the copy there. Each change is saved
at once. Comments in the file are not kept.

You can also write the file yourself. Copy a file from `assets\keymaps` to the `keymaps` folder, give it a new name, and
choose "Reload custom presets" in Settings. The file name is the preset's id: use
lowercase letters, digits, and `-`.

```toml
schema = 1
label = "My preset"

[[bindings]]
action = "copy"
keys = ["Ctrl+C"]
when = "selection"

[[bindings]]
action = "command-palette"
keys = ["Ctrl+Shift+P"]
```

- Modifiers are `Ctrl`, `Alt`, `Shift`, and `Cmd` (Mac only). Write the plus key as
  `Plus`.
- `when` is `always` (the default), `selection`, `no-selection`, or `suggestion`.
- A key combination that is not bound goes to the remote shell. That is how
  Ctrl+C interrupts a program when nothing is selected.
- A preset is rejected if two actions could apply to the same key press, or if a
  binding would block normal typing.
