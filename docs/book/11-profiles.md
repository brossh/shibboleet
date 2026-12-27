# Server profiles

[The Shibboleet Book](README.md)  /  Chapter 11 of 19

A profile is everything Shibboleet knows about one server. Where it lives, how to get in, what to open and what to be careful about. The list on the left shows your profiles.

## Add a server

In [Connect to a server](02-connect.md) you clicked **New**, filled in three fields and saved. There are quicker ways.

### Start with a similar machine

Right-click the first server and create a new server from it.

[![Use a template](images/11-01-use-a-template.png)](images/11-01-use-a-template.png)

1. Enter the new address. The username, key selection and settings came from Shop.
2. Shibboleet reminds you that passwords and tunnels stay behind.

### Import from another program

Already using PuTTY, WinSCP or MobaXterm? Try **Tools → Import servers** before you start retyping.

[![Import profiles](images/11-02-import-profiles.png)](images/11-02-import-profiles.png)

1. Choose **From a file** and pick the source program or CSV.
2. Locate the file.
3. Untick unwanted entries and import.
4. Five servers now appear in the list.

Watch it happen.

![Importing servers](images/11-import.gif)

Shibboleet understands 19 programs. Passwords it can read go into the vault too. A spreadsheet works just as well. Export it from Excel as CSV with these columns.

```text
name,host,port,user
Mail,mail.example.com,22,admin
Warehouse,warehouse.example.com,22,store
```

## Edit

Select a server, change the fields on the right and click **Save**. Until then the status line says **Unsaved changes** and **Discard** reverts them. Try to leave without saving and Shibboleet asks first.

## One machine, several ways in

A server might offer a desktop, a shared folder and a second login. Keep them in one profile.

[![Service rows](images/11-03-service-rows.png)](images/11-03-service-rows.png)

1. SSH terminal and files.
2. Windows desktop.
3. Windows shares.
4. Remote PowerShell.
5. Add another connection, even of the same kind.
6. Save to keep the changes.

Each row has its own credentials. Add SSH rows for `admin` and `root`, for example, or one RDP row per employee.

|Button|What opens|
|---|---|
|SSH|Shell and files on a Linux server|
|RDP|Windows desktop|
|VNC|Desktop on a wide range of systems|
|WinRM|Windows PowerShell. An administrator can set up remoting once on the remote machine with `Enable-PSRemoting`.|
|SMB|Windows shares|
|FTPS, WebDAV|Files without SSH|
|Telnet, Serial|Older equipment and wired consoles|

WinRM and SSH share the same search, pane controls and terminal menus. See [Remote desktops and Windows](15-desktops.md) for desktops and Windows.

## Right-click a profile

[![Profile menu](images/11-04-profile-menu.png)](images/11-04-profile-menu.png)

1. Open a session directly.
2. Open files with administrator rights.
3. Find desktop, system monitor and WinRM.
4. Use this profile as a template with a different address and no copied passwords.
5. Set a tag for grouping and search.
6. Delete the profile permanently.

[![Open with submenu](images/11-05-open-with-submenu.png)](images/11-05-open-with-submenu.png)

1. Hover over **Open with** to expand it.
2. Check the server’s health.
3. Use Mosh over a flaky link if installed on the server.

**Copy command for a shortcut** gives you a command for a desktop shortcut. Click the shortcut to sign in directly. Shibboleet needs to be running with the vault unlocked.

## Get organised

Ten servers fit in your head. By thirty you’ll want tags.

[![Group by tag](images/11-06-group-by-tag.png)](images/11-06-group-by-tag.png)

1. Tag a server, for example **Sites**.
2. Group by tag in settings.
3. The list sorts into sections.
4. Search finds tags too.

Give each server one tag. Try grouping by client or purpose, such as Sites, Office and Development. Search checks name, address, username and tag together. Use the funnel to narrow things down.

[![Filter profiles](images/11-07-filter-profiles.png)](images/11-07-filter-profiles.png)

1. Favourites.
2. Currently connected.
3. Failed logins.
4. Show everything again.

Hover over a server and click the star on its right to add a favourite.

## Work with a selection

[![Bulk actions](images/11-08-bulk-actions.png)](images/11-08-bulk-actions.png)

1. Ctrl-click several servers to reveal this button.
2. Connect to all.
3. Run one command across them.
4. Export the selection.

**Delete selected** lives in the same menu. Check the selection twice.

## Take profiles with you

Open **Profile** at the top.

[![Profile files](images/11-09-profile-files.png)](images/11-09-profile-files.png)

1. Start with an empty form.
2. Load a `.vssh` file.
3. Save the open profile to an encrypted file.
4. Restore saved values.
5. Handle all profiles in one file.
6. Collect `.vssh` files from a folder.

A single `.vssh` file uses a password you choose. Send the file to a colleague and give them the password over a separate channel, such as a phone call.

[![Save one profile](images/11-10-save-one-profile.png)](images/11-10-save-one-profile.png)

1. Choose a folder.
2. Enter the filename.
3. Click **Save** and choose the file password.

For the whole list open **Profile bundles**.

[![Profile bundles](images/11-11-profile-sets.png)](images/11-11-profile-sets.png)

1. Read a set from a file.
2. Write all profiles without passwords or private keys.

That’s handy for handing out a server list to a team. Moving to your own second computer? See profile sync in [Tools](16-tools.md).

## Delete

Right-click and choose **Delete profile**. Its saved passwords go too. The server itself is untouched.

---

[← Keeping a way back in](10-safeguards.md) · [Contents](README.md) · [Profile settings →](12-profile-settings.md)
