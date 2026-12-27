# File permissions and transfer details

[The Shibboleet Book](README.md)  /  Chapter 07 of 19

This is the chapter to come back to when something doesn’t work.

## Permission denied

The server won’t let your account do that to this file. Linux tracks permissions for the owner, the group and everyone else.

[![Permissions](images/07-01-permissions.png)](images/07-01-permissions.png)

1. Enter a numeric mode if you were given one, such as `0644`.
2. Or tick individual permissions for each group.
3. Apply.

|Mode|Typical use|
|---|---|
|0644|Ordinary file. Owner writes, everyone reads.|
|0755|Directory or program. Owner changes it, others can enter or execute it.|
|0600|A secret such as a private key. Only the owner can read or write it.|

You’ll see `0777` recommended online. That lets everyone do everything. Avoid it.

For an administrator-owned file, if you have the necessary rights, right-click the server and open SFTP as administrator. Check **Properties** first.

[![File properties](images/07-02-file-properties.png)](images/07-02-file-properties.png)

1. Check location, size, owner and modification time.

## The script fails with `/bin/bash^M`

Windows and Linux mark line endings differently. A Windows script can leave a stray `^M` on Linux. Shibboleet can fix line endings during upload without changing your local file. For a script already on the server, right-click and choose **Convert to Linux line endings**.

## Unusual filenames

Linux accepts `api:01.log`. Windows doesn’t. On download Shibboleet adjusts the name and adds a link beside the transfer listing any renames.

## The queue

Transfers wait in line and several can run together. Right-click a transfer to stop it or move it ahead.

[![File window menus](images/07-03-file-window-menus.png)](images/07-03-file-window-menus.png)

1. **Window** opens another file browser, terminal or desktop.
2. **Local** handles files on your computer.
3. **Remote** does the same on the server.
4. **Queue** controls what goes first and what waits.

Use **Toggle Enqueue paused** to line up downloads during the day and start them in the evening. Set the number of simultaneous transfers in [Application settings](17-settings.md). Parallel transfers help with lots of small files. A single large file won’t benefit.

---

[← Copy between servers](06-between-servers.md) · [Contents](README.md) · [An AI assistant on your server →](08-ai-assistant.md)
