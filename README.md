<p align="center"><img src="docs/art/cup.png" width="64" alt=""></p>

<h1 align="center">Shibboleet</h1>

<p align="center"><strong>Manage your servers and supervise AI agents from one desktop app</strong></p>

<p align="center">
  <a href="https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip"><strong>Download for Windows</strong></a> ·
  <a href="REFERENCE.md#build-from-source">Build for Linux</a> ·
  <a href="https://www.youtube.com/watch?v=b4FFUiFR2oI">Watch the demo</a> ·
  <a href="https://github.com/brossh/shibboleet/wiki"><strong>Documentation</strong></a> ·
  <a href="https://brossh.github.io/shibboleet/">Website</a>
</p>

**Shibboleet is an open-source server management console for Windows and Linux.** Check which machines are running out of disk space, compare command output across servers, move a website between hosts or open a remote desktop. Keep the connections for each machine in one profile and its credentials in a local encrypted vault.

**Delegate a task to an AI agent over MCP.** Give it read-only access to staging, require approval for changes in production and keep other servers hidden. Watch commands as they run, review file edits line by line and pause agents at any time.

**Connections** · SSH, Mosh, WinRM and Telnet for shells · RDP and VNC for desktops · SFTP, FTPS, WebDAV and SMB for files · Serial for hardware consoles.

[![Shibboleet stops an MCP agent’s proposed change to Saturday hours. The first edit is rejected, the corrected edit is approved and the agent verifies the file.](docs/art/agent-review.gif)](docs/art/agent-review.gif)

**Watch a change go through review.** The shop closes at 18:00. The agent proposes 20:00. Shibboleet holds the edit until the operator rejects it, then shows the corrected diff before saving. The last command checks the file on the server.

*Recorded in Shibboleet on a test server with scripted MCP requests and review clicks.* [Step-by-step guide](https://github.com/brossh/shibboleet/wiki/An-AI-assistant-on-your-server) · [See the split terminal](docs/art/terminal.png)

## What can I do with Shibboleet?

**[Troubleshoot a live service](https://github.com/brossh/shibboleet/wiki/Life-in-the-terminal).** Follow logs beside a shell, search every terminal and group repeated lines. Reconnect in the same pane with earlier output still visible.

**[Move a website](https://github.com/brossh/shibboleet/wiki/Copy-between-servers).** Put two servers side by side and drag folders across. Preview a mirror, queue transfers or edit a remote file in your usual editor. Recover earlier saves during the session.

**[Reach an internal dashboard](https://github.com/brossh/shibboleet/wiki/Profile-settings#tunnels).** Forward a private port over SSH. Open it in your browser or save the tunnel to start at login.

**[Manage a group of machines](https://github.com/brossh/shibboleet/wiki/Tools).** Check disk use, memory, failed services and listening ports. Run one command across connected hosts and see which answers differ.

**[Protect a production server](https://github.com/brossh/shibboleet/wiki/Keeping-a-way-back-in).** Mark important profiles, review risky shell commands and set a timed rollback before changing SSH or firewall settings on Linux.

**[Work with an AI agent](https://github.com/brossh/shibboleet/wiki/An-AI-assistant-on-your-server).** Give each assistant an expiring token, limit it to selected servers and inspect its activity. Reject a change with feedback or pause all agents.

<details>
<summary><strong>All connection types, authentication and automation options</strong></summary>

### Terminals and desktops

- **SSH** supports passwords, public keys, OpenSSH certificates, SSH agents and keyboard-interactive prompts. Manage host keys, generate client keys and use TOTP or HOTP codes.
- **Mosh** keeps an interactive session usable over changing networks when the server has Mosh installed.
- **WinRM** opens remote PowerShell with command history and completion. **Telnet** supports legacy devices on trusted networks. **Serial** connects to equipment through a local port.
- **RDP** and **VNC** put a remote screen beside your terminal. Route a desktop through SSH and save multiple desktops behind one gateway. [Desktop guide](https://github.com/brossh/shibboleet/wiki/Remote-desktops-and-Windows)

### Files and networking

- **SFTP** runs over SSH. **FTPS** connects to TLS-enabled FTP servers. **WebDAV** opens services such as Nextcloud. **SMB** browses Windows shares. **S3** requires a build with the `s3` feature.
- Mount remote folders as Windows drives or use SSHFS/FUSE on Linux. A local **FTP bridge** lets FTP-only software reach SFTP files.
- Save local, reverse and dynamic SOCKS tunnels. Connect through jump hosts, **SOCKS4**, **SOCKS5** or **HTTP CONNECT** proxies.
- Check devices and shares on your own network, wake a machine with Wake-on-LAN or unlock a prepared Linux system through early-boot SSH.

### Profiles and automation

- [Profiles](https://github.com/brossh/shibboleet/wiki/Server-profiles) group services and accounts by machine. Import existing connections, tag servers, share encrypted profiles and restore workspaces.
- [AutoIt on Windows](https://github.com/brossh/shibboleet/wiki/Automate-Shibboleet-with-AutoIt) operates controls by name. [Five example scripts](https://github.com/brossh/shibboleet/wiki/Five-AutoIt-recipes) cover disk reports, publishing, profile imports, log alerts and backup downloads.
- The built-in [MCP server](REFERENCE.md#using-shibboleet-with-an-mcp-client) accepts HTTP clients. The [technical reference](REFERENCE.md#features) also covers command-line controls, the local control API, transfer options and platform limitations.

</details>

## Watch Shibboleet in action

<p align="center">
  <a href="https://www.youtube.com/watch?v=b4FFUiFR2oI"><img src="https://i.ytimg.com/vi/b4FFUiFR2oI/hqdefault.jpg" width="480" alt="Play What is Shibboleet? on YouTube"></a><br>
  <a href="https://www.youtube.com/watch?v=b4FFUiFR2oI"><strong>▶ What is Shibboleet? · Watch on YouTube</strong></a>
</p>

## Quick start

**Windows 10/11 x64** · [Download v1.0.0](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip) · [SHA-256](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip.sha256) · [Release notes](https://github.com/brossh/shibboleet/releases/tag/v1.0.0)

Extract the whole ZIP and run `shibboleet.exe` beside its DLLs. This build is unsigned.

<a id="build-from-source"></a>

**Linux x86_64 and aarch64** · [Build from source](REFERENCE.md#build-from-source) with the listed native dependencies.

1. Create a master password for your local vault. Keep a safe copy. There’s no reset.
2. Click **New**, enter the server address and username, choose a sign-in method and click **Save and connect**.
3. Verify the host key fingerprint with your provider. Once connected, choose **Open terminal** or **Open files**.

[Follow the first connection in pictures →](docs/handbook/README.md)

## Three things to try

<details>
<summary><strong>Keep a live log beside a health check</strong></summary>

The web server is running. Is it answering requests? In the [terminal screenshot](docs/art/terminal.png), the bottom right pane asks the app how it’s doing. The top right pane shows recent requests, their status codes and how long each took.



<img src="docs/handbook/split.png" width="360" alt="Terminal menu with the three dots, Split right and Split down marked in order">

1. Open the **…** menu in the terminal’s top right corner.
2. Choose **Split right**. Use the new shell to follow your access log.
3. In that new pane, choose **Split down**. Run your health check in the bottom pane. The original shell stays free.

The screenshot uses demo data. Your log path and health endpoint will depend on the app you run.

</details>

<details>
<summary><strong>Upload a price list over SFTP</strong></summary>

Choose **Open files** in the same profile. Here the salon needs a new price list.

![SFTP showing the local folder, the remote folder and Royal Nails.csv](docs/handbook/files.png)

1. On the left, open the folder on your computer.
2. On the right, open the destination on the server.
3. Drag **Royal Nails.csv** across. If a copy already exists, check which one is newer before replacing it.

[Edit a remote file, recover a previous save or copy between servers →](docs/handbook/README.md#work-with-files)

</details>

<details>
<summary><strong>Review an AI edit that removes two lines to retire one discount</strong></summary>

The tea shop wants to retire one discount code. Why is the assistant deleting **two** lines?

![Shibboleet shows the proposed change to promo.json and asks for a decision](docs/handbook/decision.png)

1. Check the target. It’s `promo.json` on **Tea shop**.
2. Read the red and green lines together. `DELHI_KING` disappears. `CHAI10` comes back at the same discount, minus its trailing comma. That keeps the JSON valid.
3. If the change is wrong, type a reason and click **Reject**.
4. If it’s right, click **Allow**. **Decide later** leaves it pending.

[Try the approval demo in your browser](https://brossh.github.io/shibboleet/#assistant)

</details>

<a id="using-shibboleet-with-an-mcp-client"></a>

**Before connecting an agent**, check [what can run without approval](https://github.com/brossh/shibboleet/wiki/What-an-assistant-may-do). Some reads and permitted writes can run immediately. Approval rules help catch mistakes but cannot isolate a hostile agent. [MCP setup](REFERENCE.md#using-shibboleet-with-an-mcp-client) · [Known limitations](REFERENCE.md#current-limitations)

## Documentation

- [**The project wiki**](https://github.com/brossh/shibboleet/wiki) — The Shibboleet Book, a full English manual with 90 pictures and 17 short animations of the English interface, and code examples. Start with [your first session](https://github.com/brossh/shibboleet/wiki/Connect-to-a-server) or jump to [troubleshooting](https://github.com/brossh/shibboleet/wiki/Troubleshooting).
- [Technical reference](REFERENCE.md) — the full feature list, build instructions, agent permissions and roadmap.
- [Automation library](automation/autoit/README.md) · [Control names](docs/AUTOMATION-NAMES.md) · [Function reference](automation/autoit/FUNCTIONS.md)

[Report an issue](https://github.com/brossh/shibboleet/issues) · [Contributing](REFERENCE.md#contributing--support) · [AGPL-3.0-or-later](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)
