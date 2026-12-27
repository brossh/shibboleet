# Tools

[The Shibboleet Book](README.md)  /  Chapter 16 of 19

Open **Tools** at the top for jobs that go beyond a single server.

[![Tools menu](images/16-01-tools-menu.png)](images/16-01-tools-menu.png)

1. Open FTPS, WebDAV or Windows shares without SSH.
2. See devices on your network.
3. Import servers from another program.
4. Save open tabs.
5. Run a command on multiple machines.
6. Review agent activity.

## One command on many servers

Which server is running out of disk space? Ask them together.

[![Run on multiple servers](images/16-02-run-on-multiple-servers.png)](images/16-02-run-on-multiple-servers.png)

1. Choose the servers.
2. Enter the question, such as `df -h /`.
3. Run it.
4. Compare results. Matching answers share a row.

Watch it happen.

![One command on several servers](images/16-many.gif)

Connect to the servers first. Failures appear at the top. With identical output grouped, the tenth machine that disagrees with the other nine is hard to miss.

Choose non-interactive commands because nobody can answer prompts. For example, `apt upgrade -y` accepts prompts automatically. Review planned upgrades first.

## System monitor

Right-click a server and choose **Open with → Open System Monitor**. You don’t need to install a monitoring agent on the server.

[![System monitor](images/16-03-system-monitor.png)](images/16-03-system-monitor.png)

1. Urgent items first. Here a service failed.
2. Memory.
3. Disks.
4. Check listening ports and click **Forward** to create a tunnel.

If **What needs attention** is empty you can often stop there. Look for *open to the network* beside ports. It means the service listens beyond localhost, though a firewall may still limit access. Expected for a public website, worth checking for a database.

## Network scanner

Which devices are on your own network?

[![Network inventory](images/16-04-network-inventory.png)](images/16-04-network-inventory.png)

1. First address.
2. Last address.
3. Start the check.
4. See responding devices and their open ports.

Enter the bounds of your network range and click **Start**. **Quick** checks which machines respond. **Ports** also checks listening services.

> [!WARNING]
> Use only on networks you administer or have explicit permission to check. Unauthorised scans can look like an intrusion attempt.

## Workspaces

Opening the same four tabs every morning? Do it once more and save the layout under a name.

[![Saved workspaces](images/16-05-saved-workspaces.png)](images/16-05-saved-workspaces.png)

1. Open a saved set with one click.
2. Name the current layout.
3. Save it.

Tomorrow click **Open** to restore tabs, split terminals and folders.

## File addresses, Telnet, cables and a second computer

[![More tools](images/16-06-more-tools.png)](images/16-06-more-tools.png)

1. Open an FTPS, WebDAV or SMB address.
2. Use Telnet for old hardware. Passwords travel in plain text.
3. Open a serial port to a wired switch.
4. Keep the same server list on two computers.

**Telnet** still turns up on older switches and modems. It doesn’t encrypt traffic. Keep it off the internet.

**Serial** uses a cable from your computer to a switch or board. Look up the baud rate in the device manual. Common values include 9600 and 115200.

**Hosts on several computers** keeps home and work lists in step. Pick a shared folder both can see, such as cloud storage. The files are encrypted with a password you choose. Shibboleet previews differences before syncing and asks before deleting anything.

## Clipboard history

[![Clipboard controls](images/16-07-clipboard-controls.png)](images/16-07-clipboard-controls.png)

1. Stop recording before copying secrets.
2. Hide the contents from people behind you.

History remembers text you copied in Shibboleet. Store frequently used text in a named slot so new entries don’t push it out.

## Application log

Click **Log** on the strip at the bottom of the window.

[![Application log](images/16-08-application-log.png)](images/16-08-application-log.png)

1. Expand or collapse the log.
2. Search for a word.
3. Filter what appears.

When something fails look here first. Often the reason is already written out.

## About

[![Version and licence](images/16-09-version-and-licence.png)](images/16-09-version-and-licence.png)

Find the version and licence here. Shibboleet is free software under [AGPL-3.0-or-later](../../LICENSE). You can use, modify and share it. Follow the source requirements when distributing copies. If you modify it and users interact with that version remotely over a network, offer them its corresponding source as described in the licence.

---

[← Remote desktops and Windows](15-desktops.md) · [Contents](README.md) · [Application settings →](17-settings.md)
