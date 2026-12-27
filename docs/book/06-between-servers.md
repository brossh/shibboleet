# Copy between servers

[The Shibboleet Book](README.md)  /  Chapter 06 of 19

Moving a website usually means downloading everything, waiting, uploading it again, waiting some more and cleaning up your disk. You can skip the local copy.

[![From Shop to Backups](images/06-01-from-shop-to-backups.png)](images/06-01-from-shop-to-backups.png)

1. Above the left list choose another server instead of your computer.
2. Now **Backups** is on the left and **Shop** on the right.
3. Ctrl-click three entries and drag them left.
4. The folders and file arrive. Each transfer appears below.

Watch it happen.

![Copying from server to server](images/06-servers.gif)

The trick is that **Local files** above the left pane is clickable. Pick a server from that list. From there it’s the same select-and-drag routine. Data passes through memory on your computer without landing on your disk. Neither server receives the other’s password.

## Servers without SSH

Choose **Other server** from the same dropdown. The start of the address tells Shibboleet how to connect.

|Prefix|Service|
|---|---|
|`ftps://`|FTP with encryption, common on budget hosting|
|`https://`|WebDAV, used by services such as Nextcloud|
|`smb://`|Windows share or network storage at home|

Tick **Save this server** to put the address and password in the vault. Open it with one click below the profile list. Mix and match freely, from FTPS to SFTP or from a Windows share to the cloud.

> [!NOTE]
> **Keep your computer awake.** Leave Shibboleet running until the queue finishes. For hundreds of gigabytes between Linux servers, consider running `rsync` directly on one of them.

---

[← Files over SFTP](05-sftp.md) · [Contents](README.md) · [File permissions and transfer details →](07-file-details.md)
