# Your first SSH session

You’ll need the address of a server you can sign in to, your username and either a password or an SSH key. The screenshots use a test server on the same computer. Use your own address in place of `127.0.0.51`.

[Connect](#connect-to-a-server) · [Terminal](#keep-a-log-open) · [Files](#work-with-files) · [AI permissions](#before-you-connect-an-assistant) · [Troubleshooting](#if-something-goes-wrong)

## Create a vault

The first password you enter belongs to Shibboleet. It unlocks the saved credentials on this computer. You’ll enter your server password later.

Choose a master password of at least eight characters, enter it twice and click **Create vault**. Keep a copy somewhere safe. There’s no password reset for the vault.

An empty list on the left means you’re ready to add your first server.

## Connect to a server

Click **New** above the server list. The **Login** tab opens.

![The address, profile name, username and password fields on the Login tab](form.png)

1. **Address** is where to connect. Enter a hostname or IP address. SSH normally uses port 22.
2. **Name** is what you’ll see in the list. A name like *Shop · staging* can save you a nasty surprise when you also have *Shop · production* open.
3. **User** is your account on the server. Our test account is `ops`.
4. **Password** is for that account. Leave it blank if you’d like to enter it when you connect. If you have a key, change the sign-in method in the dropdown next to the username.

Click **Save and connect** at the bottom right.

### How do I know it’s my server?

Before you sign in, SSH checks the server’s identity. On a first visit you may see this window.

<img src="host.png" width="590" alt="Host key verification dialog with the SHA-256 fingerprint, Accept and Save, and Cancel marked">

1. Compare the **SHA-256 fingerprint** with the one from your hosting console or administrator. The fingerprint in this picture belongs to the test server.
2. If the fingerprints match, choose **Accept and Save**. Shibboleet can now spot a different key on a later visit.
3. If you can’t verify the key, choose **Cancel**. A server rebuild can change the key. So can connecting to the wrong machine.

### Pick a place to start

![A connected profile with Open terminal and Open files marked](connected.png)

1. **Open terminal** gives you a shell. Try `hostname` to see which machine answered.
2. **Open files** opens the SFTP browser. You can have both tabs open at once.

## Keep a log open

Suppose you’re trying to find out why a page sometimes loads slowly. You want to watch the server log and still have somewhere to type.

<img src="split.png" width="350" alt="The three-dot menu in a terminal pane includes Split right and Split down">

1. Open the **…** menu in the title bar of the terminal pane.
2. Choose **Split right**. In the new shell, run `tail -f logs/access.log` from your app directory, substituting the path to your own log.
3. Choose **Split down** in that pane if you want a third shell. Reload the page and look for the new entry in the log.

[See the three panes together](../art/terminal.png)

**A small keyboard surprise.** To copy a line from the log, use **Ctrl+Shift+C**. Plain **Ctrl+C** stops `tail`. Paste with **Ctrl+Shift+V** or **Shift+Insert**.

## Work with files

![Local files on the left, remote files on the right, with a CSV ready to upload](files.png)

1. The left side starts on your computer.
2. The right side starts on the server. Open the folder where you want the file to land.
3. Drag the file across. Drag in the other direction to download. Follow the transfer in the queue below the two lists.

[See the whole file browser](../art/files.png)

### Fix a typo without making a second copy by hand

Right-click the remote file and choose **Edit**. Your usual editor opens. When you save, Shibboleet sends the change back to the server.

Saved too soon? Keep the session open. Right-click the file again and look for previous versions. Pick the last good save. This history lasts for the session, so keep a separate backup for changes you may need to undo tomorrow.

### Send a backup to another server

Open the **Local files** dropdown above the left pane and choose your backup server. You now have two remote folders. Check the names on both sides before dragging the backup across.

The data passes through your computer’s memory. You don’t need space for a second copy on your disk. Keep Shibboleet open until the transfer finishes.

## Before you connect an assistant

You can leave MCP off and use everything above. MCP is the interface an AI assistant uses to ask Shibboleet to work on a server.

For a first try, give the assistant its own token, limit it to a test server and choose read-only access. Ask it to check free disk space. Open **Agent activity** to see what it ran and what came back.

When you’re ready to allow edits, choose a mode that asks you to confirm changes. Here’s an example from a shop’s discount list.

![Proposed change to a discount file, with the path, diff, feedback field and Allow button numbered](decision.png)

1. **Where?** Read the server name and full path. The file here is `/srv/shop/app/promo.json`.
2. **What changes?** Red shows the old lines. Green shows the replacement. The last discount goes away, so the previous line loses its comma.
3. **Something wrong?** Add a reason before clicking **Reject**. For example, “Keep this discount until the end of the month.”
4. **Looks right?** Choose **Allow**. If you need to check with the shop owner first, choose **Decide later**.

Some commands can run immediately. Granting access to a folder can also let the assistant write there without a separate prompt for each edit. **Pause agents** interrupts agent work. It won’t reverse changes already made.

Approval checks can catch mistakes. A malicious agent may still cause harm, and secrets in command output can reach the assistant. Only connect a client you trust.

[MCP setup and examples](../../REFERENCE.md#using-shibboleet-with-an-mcp-client) · [Limits of the checks](../../REFERENCE.md#current-limitations)

## If something goes wrong

- **Connection timed out.** Check the address and port. If this server is on a private network, check whether you need your VPN.
- **Permission denied.** Check the username and sign-in method. The vault password only unlocks Shibboleet.
- **The terminal works but files won’t open.** Ask the administrator whether SFTP is enabled for your account.
- **Still stuck?** Open **Log** at the bottom of the window. If you [report an issue](https://github.com/brossh/shibboleet/issues), include the error and your operating system. Remove credentials and private addresses first.

[Back to Shibboleet](../../README.md) · [Technical reference](../../REFERENCE.md)
