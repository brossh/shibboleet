# Files over SFTP

[The Shibboleet Book](README.md)  /  Chapter 05 of 19

It’s often easier to drag a web page, backup or log across the screen than to type a command. SFTP uses your SSH connection. Once you’re in, there’s no second password. Click **Open files** in the profile.

[![File browser](images/05-01-file-browser.png)](images/05-01-file-browser.png)

1. Your computer on the left.
2. Server on the right.
3. Current folder. Type a path and press Enter to jump there.
4. Go up one level.
5. Upload the selection.
6. Download the selection.
7. Filter names by a word.
8. Compare both folders.
9. Decide how to handle existing files.

## Upload and download

[![Sending a file](images/05-02-sending-a-file.png)](images/05-02-sending-a-file.png)

1. Select a file and click **Upload**.
2. Check the transfer row at the bottom for **Done**.
3. For larger files watch bytes sent, speed and time remaining.
4. Find the file on the server.

Watch it happen.

![Uploading files](images/05-send.gif)

You can also drag between lists. Hold Ctrl for individual files or Shift for a range. Folders travel whole. Shibboleet totals up a folder before uploading so it can warn you about insufficient space before you’re halfway through. If the connection drops it retries automatically.

## That name already exists

[![Name conflicts](images/05-03-name-conflicts.png)](images/05-03-name-conflicts.png)

1. Compare sizes, dates and the *newer* label.
2. Keep both by adding a timestamp to the incoming name.
3. Overwrite the old file. The red is there for a reason.
4. Leave things as they are.
5. Defer this file while the others continue.

If the server copy is newer, replacing it could erase somebody’s work. For a big batch, set a policy in the **Ask if file exists** dropdown below the list.

## Fix a file on the server

Right-click it and choose **Edit**.

[![Remote file menu](images/05-04-remote-file-menu.png)](images/05-04-remote-file-menu.png)

1. Use your normal editor. Saving sends the file back.
2. Open a terminal in this directory.
3. Download a copy.
4. Delete permanently. There’s no remote recycle bin.
5. Fix a script written on Windows.
6. Set who can read, change or run it.

Shibboleet remembers saved versions until the session ends. Made a mess? Right-click, choose **Earlier versions** and restore yesterday’s copy. Or, more likely, the one from five minutes ago.

## What’s different?

[![Compare folders](images/05-05-compare-folders.png)](images/05-05-compare-folders.png)

1. Count files unique to each side and files that differ.
2. A plus means only this side has it.
3. An asterisk means both sides have different copies.
4. Press the compare button again to turn it off.

Handy when you can’t remember whether you uploaded the last fix or only meant to.

## Keep the server up to date

[![Local menu](images/05-06-local-menu.png)](images/05-06-local-menu.png)

1. Mirror a folder. Preview changes first.
2. Automatically upload local saves.

Watch it happen.

![A saved file goes to the server by itself](images/05-auto.gif)

**Mirror to remote** makes the destination match your folder. **Delete files not in the source** really does delete them. Click **Preview** first.

**Upload changes automatically** watches the folder while the tab stays open. Save a file and it goes up. This mode doesn’t delete files. If somebody changed the server copy, Shibboleet asks first.

## Deletion

[![Confirm deletion](images/05-07-confirm-deletion.png)](images/05-07-confirm-deletion.png)

1. Read exactly what will disappear.
2. The safe choice is selected so a stray Enter won’t delete anything.

Local files go to the recycle bin. Server files are gone for good.

## Three shortcuts

**Keep folders together.** Click **Follow the terminal** above the lists to make the right pane follow your shell. From the terminal, right-click and choose **Show this folder in the file window**.

**Use a drive letter.** Right-click a folder and choose **Connect as a Windows drive**. Open it from Explorer or another program. The Windows client’s default per-file limit is about 50 MB. Use the file browser for larger transfers.

**Read just the tail.** No need to fetch a two-gigabyte log. Right-click it and download only the end.

---

[← SSH keys instead of passwords](04-ssh-keys.md) · [Contents](README.md) · [Copy between servers →](06-between-servers.md)
