# Profile settings

[The Shibboleet Book](README.md)  /  Chapter 12 of 19

A profile has eight pages. Day to day you’ll mostly use the first. We covered **Login** in [Connect to a server](02-connect.md), so let’s walk through the others from left to right. Click **Save** when you’re done.

## Options

[![Connection options](images/12-01-connection-options.png)](images/12-01-connection-options.png)

1. Reconnect automatically after a drop.
2. Ask before risky commands.
3. Set agent permissions.
4. Store the administrator password to save typing.
5. Choose what opens after login.
6. Inherit settings from another profile and follow its changes.

If you tick just one box, try **Automatically reconnect**. Terminal opening (5) is off by default. Choose **After successful connection** to save a click every time you sign in.

Inheritance (6) helps with a row of identical servers. Configure one and let the rest follow it. Change a single setting in a child profile to make that one value independent.

## Terminal

[![Terminal preferences](images/12-02-terminal-preferences.png)](images/12-02-terminal-preferences.png)

1. Copy as soon as you select text.
2. Click to open links.
3. Pick colours.
4. Record screen output to a file.
5. Run a command automatically after login.

Change the colour scheme if text is hard to read. Session recordings can include everything on screen. Shibboleet removes passwords it recognises. Inspect recordings yourself before sharing them.

## SSH

[![SSH negotiation](images/12-03-ssh-negotiation.png)](images/12-03-ssh-negotiation.png)

1. Algorithm lists. The client negotiates a compatible choice with the server.
2. Require a post-quantum option. Older servers may no longer connect.
3. Set response timeouts and keepalive intervals.

Most people can leave this page alone. If a legacy host reports an algorithm mismatch, check what it supports with your administrator. At the other extreme, if your policy requires post-quantum key exchange to protect recorded sessions against future decryption, use option 2.

## Tunnels

A database or admin page is deliberately closed to the outside world. You still need to reach it. A tunnel makes the service available at an address on your computer.

[![Local port forwarding](images/12-04-local-port-forwarding.png)](images/12-04-local-port-forwarding.png)

1. Local port 8080 leads to port 80 on the server.
2. Save the rule in the table to open it automatically at login.

Watch it happen.

![Adding a tunnel](images/12-tunnel.gif)

Connect, then visit `http://127.0.0.1:8080` in your browser. You’ll see the remote site even if it has no public address.

**Local** forwards bring a remote service to you. You’ll use these most often. **Remote** forwards let the server reach a service on your computer, useful for showing someone an app you’re developing.

Skip the form by clicking **Forward** beside a port in the system monitor. See [Tools](16-tools.md).

## Files

[![Mount a remote folder](images/12-05-mount-a-remote-folder.png)](images/12-05-mount-a-remote-folder.png)

1. Show it in Windows Explorer as a drive after login.
2. Choose a drive letter.
3. Try it immediately.

Once saved, the folder appears as a drive whenever you connect.

## Unlock

[![Boot and wake options](images/12-06-boot-and-wake-options.png)](images/12-06-boot-and-wake-options.png)

1. Unlock an encrypted disk remotely.
2. Wake a sleeping computer over the network.

An encrypted server can sit waiting for a passphrase at boot with nobody nearby. Shibboleet can supply it remotely if you’ve configured Dropbear, a small SSH server that runs before the main system starts.

For a sleeping machine, Shibboleet sends a Wake-on-LAN packet using its MAC address. This usually works on the same network and must be enabled in the firmware.

## Notes

[![Notes for your future self](images/12-07-notes-for-your-future-self.png)](images/12-07-notes-for-your-future-self.png)

Write down what you’ll ask yourself in six months. Where’s the site? When are backups taken? Who do I call? Keep passwords in their dedicated fields.

## Proxies and jump hosts

Return to **Login**, expand the arrow at the end of the SSH row and click **Proxy settings**.

[![Choose a route](images/12-08-choose-a-route.png)](images/12-08-choose-a-route.png)

1. Override defaults for this server.
2. Use a proxy if outbound connections require one.
3. Sign in to a jump host first and continue from there.

The third option is common on company networks where only one machine faces the internet. Enter that machine’s address and Shibboleet will reach the internal servers through it automatically.

---

[← Server profiles](11-profiles.md) · [Contents](README.md) · [Automate Shibboleet with AutoIt →](13-autoit.md)
