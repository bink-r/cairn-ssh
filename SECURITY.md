# Security

## Report a problem

Please do not open a public issue. Use "Report a vulnerability" under
[Security](https://github.com/bink-r/cairn-ssh/security) in this repository. Only the maintainer sees it.

Only the newest version gets fixes.

## Rules that every change has to keep

1. There is no way to connect without a host key decision. `Connection::open` requires one.
2. Nothing about the user is sent before the host key is accepted. Secrets are read from the keychain only after it.
3. A changed key can never be trusted "once", and needs a tick next to its fingerprint. A revoked key is
   always refused.
4. If Cairn's `known_hosts` cannot be read, the connection stops. It is never treated as empty.
5. OpenSSH's own `known_hosts` is read and never written.
6. A secret is found by id, address, port, and user together, so editing `hosts.toml` cannot send a password to
   another server. It is saved only when the user chose so and after a login with it succeeded.
7. Errors never carry a secret. Errors about `hosts.toml` never quote the file, and errors of keyring-core are converted,
   because some hold the secret they failed on.
8. SHA-1 signatures are not offered. SHA-1 is used only to look up hashed names in `known_hosts`.
9. Remote output is untrusted: titles, control sequences, and combining characters have limits, and programs cannot reach
   the clipboard.
10. In dialogs "Cancel" has the first focus, except where a password is typed. Keys held from before a dialog opened
    are ignored, and so are clicks on the agreeing buttons of the host key dialogs in the first half second.
11. Only the user changes which tab is on screen, and only the shown tab opens dialogs. Typed text, a paste, and an
    answer reach only the tab they were meant for, also when the user switches in the same frame.
12. The name on a tab never comes from the server, which could imitate another one.
13. A key held from a dialog or the palette does not reach the shell behind it.
14. A name from a server is one name and never a path. `RemoteName` and `LocalName` refuse everything else, so a server
    cannot choose where a file lands.
15. Text from a server, and paths that hold such text, go through `readable()` before they are shown.
16. Nothing is replaced without a question. Data goes to a temporary file next to the target, which gets its real name
    only when it is complete.
17. Listings, depth, and memory for a transfer have limits, and sizes from a server are only hints.
18. Downloaded files are never opened and never made executable. Local files are read only when they were chosen or dropped.
19. In the first half second, no key and no click agrees to a question that a transfer asks. A choice in a file picker
    counts only for the connection it was opened for.
20. Connecting again uses the same way as the first connection, host key check included. It stops after any refusal, after a
    question to the user, and after 24 attempts. Only a saved host connects again by itself, because a typed secret is
    never kept.
21. Nothing that was typed, pasted, asked of the files, or chosen for one shell reaches the next one.
22. What is written down about a crash is the version and the place in the code. The message of a panic is never written
    or, in a release build, printed.
23. A command is only ever read from the screen, after the prompt of the shell. Keys that were sent without an echo are never
    shown, suggested, or remembered.
24. Taking a suggestion types text and nothing else. It never sends Enter or another control character.
25. Remembered commands are on disk only encrypted, bound to their host, with the key in the keychain. Without a
    keychain there is no file. Commands of one host are never offered on another.
26. What begins with a space or seems to hold a secret is not remembered. Forgetting also deletes the file, and
    forgetting everything also the key.
27. Commands never appear in errors, logs, or crash data. Names of programs from the server are only compared.
28. Only a click or a key of the user opens a terminal on this computer. Nothing from a server can, and what is typed reaches only
    the tab on screen.
29. PowerShell is started by its full path, in quotes, and never looked up in `PATH`.
30. Commands in a local terminal are never followed, suggested, or remembered.
31. The prompt of a database program is not the prompt of a shell. What a newer version recognizes as a secret also leaves the
    files that an older one wrote.
32. A replaced file on the server never gives a group rights that were meant for another group.

The tests cover most of these. For a new rule, break the code on purpose once, to see that a test notices.
