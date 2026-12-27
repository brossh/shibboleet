# Remote desktops and Windows

[The Shibboleet Book](README.md)  /  Chapter 15 of 19

Sometimes you need the screen itself. A machine is stuck at boot, an application won’t open in accounting or the file you need is on your desktop at home. Open the screen in a tab beside your terminals. Add connections on **Login** as shown in [Server profiles](11-profiles.md).

## VNC for almost any screen

VNC sends you a picture of a remote screen and sends your mouse and keystrokes back. Hosting providers often call it the server console. You’ll also see it on Linux desktops and virtual machines.

[![Shop over VNC](images/15-01-shop-over-vnc.png)](images/15-01-shop-over-vnc.png)

1. Add VNC, enter its password, save and open.
2. Click the machine’s screen to type.
3. Sign in. The banner tells you where keystrokes are going.

Watch it happen.

![Working on a screen over VNC](images/15-vnc.gif)

Here you’re looking at Shop as if you sat in front of its monitor. You can type the same commands as over SSH. The big difference is that an independent console can still work when SSH is broken. Locked yourself out with a settings change? This can be your way back.

The VNC setup shown uses its own password without a username. You then sign in to the operating system inside that screen.

[![Desktop toolbar](images/15-02-desktop-toolbar.png)](images/15-02-desktop-toolbar.png)

1. Fit the remote screen to your window.
2. Show actual pixels and scroll if necessary.
3. Send Ctrl+Alt+Del to the remote computer.
4. Hide the profile list to gain space.

You can’t drag across a console picture to copy the characters as terminal text.

> [!WARNING]
> Don’t assume VNC encrypts the session. For an internet connection use **Connect through SSH** so the traffic goes through an encrypted tunnel.

## RDP for Windows desktops

Enable **Remote Desktop** under System settings on the remote PC. Windows Home can’t host an incoming desktop session. Use a supported edition such as Pro or Windows Server.

Expand the arrow at the end of the RDP row.

[![Remote Desktop settings](images/15-03-remote-desktop-settings.png)](images/15-03-remote-desktop-settings.png)

1. Enter another computer’s address or leave it blank for the profile host.
2. Go through SSH to keep the desktop port private.
3. Enter the work domain or leave it blank at home.
4. Use full screen.
5. Copy here and paste there.
6. Add another computer behind the same server.

Use option 2 when you have an SSH gateway. Avoid exposing the desktop port directly to the internet. **Another computer** (6) lets one office profile hold ten desktops behind a single gateway. As with VNC, click the screen to start typing.

## WinRM for PowerShell

If you only need to restart a Windows service, skip the desktop. WinRM gives you a remote PowerShell session. For initial setup an administrator on the target machine can run the following command.

```powershell
Enable-PSRemoting
```

This enables incoming remoting connections. Use it only on a machine that needs them.

[![WinRM login](images/15-04-winrm-login.png)](images/15-04-winrm-login.png)

1. Enter the Windows administrator account used in this example.
2. Supply the address if this is another computer.
3. Verify the remote machine’s certificate.
4. Open the console.

Verification (3) is on by default. Windows may use a self-signed certificate. Shibboleet shows the fingerprint for you to verify before sending the password. If there’s no certificate it may offer **Use port 5985**. Even with message encryption you lose certificate-based identity verification. Keep this fallback to a trusted private network.

You’ll recognise the terminal, search, splits and saved commands. Try two read-only checks.

```powershell
Get-Service | Where-Object Status -eq Stopped    # Which services are stopped?
Get-PSDrive -PSProvider FileSystem               # How much disk space is free?
```

## Which one should I use?

|Job|Connection|
|---|---|
|Everyday Linux administration|SSH|
|Linux with broken SSH|Independent VNC console from your hosting provider|
|A graphical Windows application|RDP|
|A couple of Windows commands|WinRM|
|Retrieve a Windows file|SMB share, see [Copy between servers](06-between-servers.md)|

---

[← Five AutoIt recipes](14-recipes.md) · [Contents](README.md) · [Tools →](16-tools.md)
