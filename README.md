<div align="center">

# Shibboleet

**[Download for Windows x64 · v1.0.0 (portable ZIP)](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip)**

<img src="docs/art/intro.webp" alt="Shibboleet and the family from Raj’s Tea" width="680">

**The SSH workbench you can trust with both yourself and your AI agent.**

[**Try the interactive demo**](https://brossh.github.io/shibboleet/) · [**Development story**](https://brossh.github.io/shibboleet/story.html) · [**Quick start**](https://brossh.github.io/shibboleet/guide.html)

</div>

`Shibboleet` is a Rust desktop SSH client that puts your daily server tools in one local window: terminal, SFTP, tunnels, an encrypted vault, and multi-protocol access (RDP, VNC, WinRM, Telnet, Serial, Mosh, SMB). It also gives AI agents safe access through **MCP**. Commands that only look, or write only to temporary folders and to folders you opened, run live in the same terminal you are watching. Unknown programs and scripts, other changes and dangerous commands wait for you, with a decoded preview of **what will actually run** or the exact difference in the file.

> **Local profiles** · **Windows and Linux** · **Optional MCP integration** · **AGPL-3.0-or-later**

- [Why Shibboleet exists](#why-shibboleet-exists)
- [How the AI-agent safety model works](#how-the-ai-agent-safety-model-works)
- [Using Shibboleet with an MCP client](#using-shibboleet-with-an-mcp-client)
- [Features](#features)
- [Why Shibboleet instead of…](#why-shibboleet-instead-of)
- [Install](#install)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Known limitations & roadmap](#known-limitations--roadmap)
- [Third-party code & licensing](#third-party-code--licensing)
- [License](#license)

---

## Why Shibboleet exists

**The 2:00 AM problem.** Production is running out of disk space. You ask your AI assistant to inspect and clean it up. A minute later it proposes a command containing nested `base64`, `bash -c`, and `$(...)` substitutions. Approving blindly is reckless; rejecting everything means debugging manually until morning.

Letting AI agents touch real servers usually forces a bad trade-off:

1. Give the agent a raw shell and hope it never hallucinates a destructive command.
2. Manually approve every `ls` and `df -h` until approval fatigue sets in and you start clicking **Allow** without reading.

**Shibboleet takes a third path:** fast hands for the agent, final word for the human, enforced by deterministic code rather than another LLM.

Separately, the SSH client itself is usually a pile of tools: profiles in one app, SFTP in another, tunnels in a shell history, keys in `~/.ssh`, host fingerprints nobody checks. Shibboleet puts them in one window.

---

## How the AI-agent safety model works

Shibboleet (`shibboleet`) includes a built-in MCP server, served over HTTP by the running desktop app. It binds to `127.0.0.1` by default and is protected by a 256-bit bearer token (owner-only file permissions) plus strict `Origin`/`Host` header checks. There is no hidden channel: every agent command runs in the same live **Shared Terminal** you see, and every step is listed in the **Agent activity** panel.

```mermaid
sequenceDiagram
    participant Agent as AI Agent
    participant MCP as Shibboleet MCP server
    participant Cls as command_risk.rs (rules, no AI)
    participant Human as Human (GUI)

    Agent->>MCP: run_command
    MCP->>Cls: parse & classify shell string
    Note over Cls: Only looks (df -h, grep, uptime): runs live in the shared terminal.<br/>Unknown, changing or dangerous: queued for approval.
    Cls->>Human: Approval card + "What will actually run" decoded preview
    MCP-->>Agent: pending_approval (command NOT executed)
    Human->>MCP: Approve or Reject (with reason)
    MCP-->>Agent: Status + human feedback via get_action
```

### Core guardrails

- **Deterministic classifier (`command_risk.rs`), no AI in the loop.** Plain Rust rules parse pipelines, chains, substitutions, here-docs, and wrappers (`sudo`, `ssh`, `sh -c`, `xargs`). It cannot be prompt-injected, behaves identically every time, and fails closed: anything it cannot reliably parse (unclosed quotes, variable command names, `curl | sh`, `eval`) goes to the human. Commands that only look (`uptime`, `df -h`, `tail`, `grep`), or write only to temporary folders and to folders you opened, run immediately. Programs and scripts Shibboleet does not know, writes elsewhere, deletions, uploads, changes with root rights, and dangerous commands such as `rm -rf`, service stops, firewall rules, package installs and user changes wait for approval. An unknown script is read before it runs. Code for Python, Node, PHP, Perl, Ruby and awk has to name the files it reads; code that puts a name together, is written in another encoding, or writes a text nobody can read into a file waits for you. So does code that loads modules from another place, or runs in a folder where a file such as `json.py` would take the place of a module. You can allow one program, or one script while its contents stay the same, until the session ends. The check is a help, not a guarantee.
- **"What will actually run" decoded preview.** Before you approve, Shibboleet decodes nested `base64`, expands `bash -c`, `$(...)`, here-docs and interpreter payloads, and escapes invisible/bidi Unicode characters. If a payload cannot be decoded statically, you get an explicit warning.
- **Human-only decisions.** No auto-approve timers and no MCP `approve` tool. The agent can only wait (`get_action` waits up to 100 s and approves nothing). If you reject a command with a reason (e.g. *"configure logrotate instead"*), the agent receives `REJECTED` with your exact feedback and an instruction not to retry or bypass.
- **Limits for each server and each assistant.** A server is hidden, watch only, read and diagnose, confirm every change, or work and ask about dangerous steps. Each assistant can have its own token with its own servers, folders and end date. The smaller limit counts.
- **Secrets are cut out.** Passwords, keys and tokens in what agents read are replaced where they can be recognised. Reading `/etc/shadow`, private keys, `.env` and the like waits for you.
- **sudo without showing the password.** Save it in the vault; the agent writes `sudo` wherever it needs it, such as `npm run build && sudo systemctl restart app`, and after one decision the command runs as it was written. The password goes to `sudo` over a channel of its own. Only the `sudo` calls that stand in the allowed text, or in a script it starts, run as root, and the question lists those of the script: the build in the same command gets neither the password nor a permission of `sudo`, and a call it makes by itself is refused with an explanation. What `sudo` starts for an agent cannot ask questions in the terminal; the agent sends the answer along, such as `echo y | sudo ufw enable`. Changes with root rights still ask.
- **Hard boundaries.** Agents can **never** unlock the vault, decide on host keys, change settings, or manage profiles/keys. Passwords and auth prompts cannot be passed over MCP. They see saved profiles by name and address only.
- **File changes are reviewed as differences.** Writing, editing, moving, uploading, deleting, changing permissions and tunnels wait for you. You see the exact difference or the list of files; if the file changes before you decide, nothing is written. For a longer job you can open one folder of a session: changes inside it, also by commands, then run at once, while deletions, permissions, uploads, login files and system paths still ask. Looking at files and downloads to the agent folder (`Downloads/Shibboleet`) run at once.
- **You see everything, live.** The **Agent activity** panel lists each command, file change, transfer and message of the agent with its reason, result and time. From there you can stop one action, take a file change back, jump to the place, or save the list to a file. The file tab follows the agent to the folder it works in.
- **Kill switch.** **Pause agents** interrupts execution and pauses all new agent actions; resuming is GUI-only. A single action can be stopped on its own.
- **Decision log.** Every proposal, approval, rejection and completion is written to an owner-only decision log (`~/.local/share/shibboleet/agent-decisions.jsonl`), without typed text or contents of files and with recognised passwords and keys cut out.
- **Work journal (off by default).** Turn it on in *Settings → AI & MCP* to keep what agents did on this computer: time, server, command, reason, result, and the error text of what failed. Filter it, add your own notes, and save a report (Markdown) or a table (CSV) with *Tools → Work journal*. Typed text, contents of files and output of commands that worked are never saved. Passwords, keys and tokens are cut out where they can be recognised; a secret without any mark cannot be, so keep secrets out of commands.
- **Testing agents (off by default).** *Settings → AI & MCP → Testing agents* keeps a full log of every MCP request, answer and check decision, for studying what an agent tries. A request that cannot be written to the log is refused. Known kinds of passwords, keys and tokens are cut out, but answers of the server are kept, so use it on test servers. A second box refuses at once whatever would wait for your decision.

> **Honest scope.** `command_risk.rs` is a guardrail against *accidental* destructive commands, **not** a sandbox against a hostile or compromised agent. See [Known limitations](#known-limitations--roadmap).

> **Challenge: break the classifier.** Think you can sneak a destructive command past `command_risk.rs` or hide a payload from the decoded preview? Open an issue. Every valid bypass becomes a permanent regression test.

---

## Using Shibboleet with an MCP client

1. Start Shibboleet (`shibboleet`) and turn on **Allow HTTP connections** in the GUI's MCP window (*AI assistant connection (MCP)*). The endpoint address and token can be copied from that window. By default it listens on **`http://127.0.0.1:8765/mcp`**.
2. The bearer token is stored in **`~/.local/share/shibboleet/mcp-token`** on Linux and in **`%LOCALAPPDATA%\shibboleet\mcp-token`** on Windows (owner-only). It can be regenerated from the GUI. **Treat it like a password and never commit or paste it anywhere.**
3. Point your MCP client at the URL and send the token as a header. Generic example (the exact config format depends on your client):

```json
{
  "mcpServers": {
    "shibboleet": {
      "url": "http://127.0.0.1:8765/mcp",
      "headers": { "Authorization": "Bearer <contents of the mcp-token file>" }
    }
  }
}
```

Quick check from a Linux shell (the token is read from the file, not typed):

```bash
curl -s http://127.0.0.1:8765/mcp \
  -H "Authorization: Bearer $(cat ~/.local/share/shibboleet/mcp-token)" \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
```

The same in PowerShell on Windows:

```powershell
$token = Get-Content "$env:LOCALAPPDATA\shibboleet\mcp-token"
Invoke-RestMethod http://127.0.0.1:8765/mcp -Method Post -ContentType 'application/json' `
  -Headers @{ Authorization = "Bearer $token"; Accept = 'application/json, text/event-stream' } `
  -Body '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"powershell","version":"0"}}}'
```

Shibboleet connects assistants over HTTP only; keep `shibboleet` running while an agent uses it. To let other computers connect, listen on the network address of this computer or on `0.0.0.0`; clients then have to use the IP address, not a host name.

The server has 29 tools. Each answers with a typed result, and every action has the same life: `completed`, `running`, `pending_approval`, `rejected`, `failed` or `cancelled`.

| Group | Tools |
| --- | --- |
| Overview and connection | `get_overview`, `list_profiles`, `connect`, `diagnose_login` |
| Commands | `run_command`, `run_on_hosts`, `get_action`, `cancel_action` |
| Terminal | `read_terminal`, `write_terminal` |
| Files | `sftp_list`, `sftp_stat`, `sftp_read`, `sftp_hash`, `sftp_write`, `sftp_edit`, `sftp_mkdir`, `sftp_move`, `sftp_copy`, `sftp_delete`, `sftp_chmod` |
| Transfers | `sftp_download`, `sftp_upload`, `sftp_sync`, `list_transfers` |
| Tunnels | `list_tunnels`, `open_tunnel`, `close_tunnel` |
| Telling you | `report_progress` |

There are also resources (`brossh://overview`, `profiles`, `tunnels`, `transfers`, `help`, and the log of a session) and ready-made prompts: `check_server`, `change_config`, `deploy_folder`, `compare_servers`, `fix_login`.

> **Note.** To keep an assistant to certain servers, give it its own token in the MCP window and choose its servers, folders and end date there. The core enforces these limits for every request. The `--profile` option of the separate `shibboleet-mcp` program (for developers, not in the packages) is enforced in the same way.

---

## Features

Shibboleet is a daily-driver workbench for sysadmins, DevOps/SREs and security engineers, not just an MCP wrapper.

<details>
<summary><strong>1. Connections &amp; authentication</strong> (SSH, TOTP, port knocking, jump hosts, obfuscation)</summary>

- **Auth methods:** password, keyboard-interactive (and fallback), public key with passphrase, OpenSSH certificates, `ssh-agent`, interactive prompts.
- **Built-in TOTP/HOTP:** base32 secrets stored in the profile (RFC 6238: SHA-1, SHA-256, SHA-512).
- **Port knocking:** configurable port sequence and delay before connecting.
- **Jump hosts &amp; proxies:** SOCKS4, SOCKS5, HTTP CONNECT, exclusion lists, local/remote DNS resolution; jump hosts with their own user/port.
- **Traffic obfuscation:** *Legacy (RC4)* with a keyword, and *"Obfs4"*, which is **XOR + padding**, not the real obfs4 protocol. It masks the stream; it does not replace SSH encryption.
- **Per-profile SSH tuning:** KEX, host keys, ciphers, MACs, compression (zlib priority), rekeying, strict KEX, DH GEX minimum, keep-alive, connect timeout.
- **Reconnect in place** (by hand or automatic): the same tab and panes, with the earlier output kept and the shell back in the folder where you were; login actions (open terminal / SFTP / RDP), local command, idle logout.
- **OpenSSH compatibility &amp; Smart Paste:** reads `~/.ssh/config`. Paste raw credentials (`Host: … Login: … TOTP: …`) to auto-fill the form (with *Undo paste*). Understands `ssh`, `rdp`, `vnc`, `telnet`, `mosh`.
- IPv6 and outbound interface binding.

</details>

<details>
<summary><strong>2. Encrypted vault, profiles &amp; keys</strong> (local-first, zero cloud)</summary>

- **Encrypted vault:** local SQLite, **AES-256-GCM**, **Argon2id** key derivation; secrets zeroized in memory. It locks after a time you choose and together with Windows.
- **Post-quantum:** SSH offers ML-KEM hybrids first (RFC 10042), then `sntrup761x25519` for OpenSSH 9.0 to 9.8, and the log says what a connection got; a profile can refuse everything else. FTPS and WinRM over TLS offer X25519 with ML-KEM-768 first. The vault and `.vssh` files use only a password and AES-256, which has no public key to break. RDP, VNC, SMB, Telnet and Mosh are up to the other side.
- **Protected process (Windows):** other programs without administrator rights cannot read or change its memory. The hashes of the shipped DLLs are part of the program, which checks each one before it loads it; all other DLLs come from the Windows folder. Window hooks and AppInit DLLs are refused, a DLL from an unprotected folder is reported in the log, and the vault key lies encrypted in memory between two uses. An administrator can get around all of this, so work without administrator rights and with UAC on.
- **Portable `.vssh` profiles:** export/import single encrypted profiles, link a profile to a file on disk, recent-files list; bulk profile packs with folder scanning and deduplication.
- **KeePass import** (`.kdbx`), and import of servers from 19 programs and CSV tables: PuTTY, WinSCP, MobaXterm, Termius, Xshell, SecureCRT, mRemoteNG, the OpenSSH config and others, with the passwords that can be read.
- **Same settings as another host:** a host follows another one in the groups of settings you choose.
- **The same hosts on several computers** through your own folder (OneDrive, Syncthing, a network drive): one encrypted file for each host, the differences shown first, no service of ours.
- **Key manager:** generate Ed25519, RSA 2048/3072/4096, ECDSA P-256 and the post-quantum ML-DSA-44 + Ed25519 (`ssh-mldsa44-ed25519`, for OpenSSH 10.6 or later); import, change passphrase, rename, export public key. A built-in `ssh-agent` socket serves Shibboleet keys.
- **Known-hosts manager:** view, import, export, delete entries.
- Profile notes and colored tags that travel with the profile.

</details>

<details>
<summary><strong>3. Terminal</strong> (Alacritty engine, splits, system monitor, secret-safe clipboard)</summary>

- Alacritty terminal engine with tabs and recursive split panes; color schemes, transparency, cursor styles, fonts (6–32 pt), line spacing, scrollback 1,000–100,000 lines with smooth scrolling and a wide scroll bar, scrollback search.
- **Shell integration:** prompt/command/output awareness, exit codes, prompt jumping; clickable URLs and keyboard hints.
- **Typing assistance:** syntax highlighting, ghost autosuggestions from history and local context, path completion.
- **Safety:** multiline paste confirmation, invisible-character stripping, clipboard history with secret protection (never stores private keys or TOTP secrets).
- **Protected servers:** a red mark everywhere, and a dangerous command typed at a shell prompt waits for a second look. A guard against mistakes, not a sandbox.
- **Agentless system monitor:** starts with what needs attention (full disks, failed services, memory, load, clock, pending restart); uptime, load, RAM/swap, disks, top processes over SSH, with nothing installed on the server.
- **Find in all terminals:** the selected text in the output of every open SSH terminal, one click from the line.
- **Output without repeats:** a copy of the output where equal lines fold into one with a count and *Hide lines like this* removes the noise.
- **Way back:** before a firewall, network or SSH change the server saves its settings and undoes the change by itself after a few minutes, even with the connection lost, unless you confirm that a new connection works (Linux, root or sudo).
- **Since your last visit:** one line after the login with what changed: disks, services, settings, ports, updates.
- **Live numbers:** addresses, ports and process numbers in the output explain themselves under the pointer, with a button to open the server they belong to.
- **Prepared commands**, selected lines as quoted arguments, snippets with blanks (`restart {{service}}`), errors and your own words in colour, session recordings with secrets cut out.
- **Listening ports** of the server with one-click forwarding.
- X11 and agent forwarding, OSC 52, code pages, command palette.

</details>

<details>
<summary><strong>4. SFTP &amp; file transfers</strong> (dual-pane, queue, mirroring, FUSE mount, FTP bridge)</summary>

- **Dual-pane manager** with Cut/Copy/Paste, chmod, symlinks, server-side copy and SHA-2 hashing; SFTP v3 and v6 with configurable request pipelining.
- **From server to server:** choose another server in the left panel and drag files and folders across. Any kind goes with any other: SFTP, FTPS, WebDAV, Windows shares, and S3 in builds that have it. The copy fills the lines to both servers at once and never touches your disk. It resumes after a pause or a lost connection of either one; only a file on its way to WebDAV or S3 starts again, because these cannot add to a file. Two folders of one server are copied on the server itself where it can do that.
- **Saved servers without SSH:** an FTPS, WebDAV, SMB or S3 address can be saved with its password in the encrypted vault. One click in the profile list or in the menu of the left panel opens it, and its unfinished transfers go on after a restart.
- **Fast transfers:** many requests are on their way at once, and Shibboleet opens more connections and channels to a server for as long as that makes copying faster (you set the limit; 0 keeps everything on one connection). The small files of a folder go hundreds at a time.
- **Transfer queue:** pause/resume from offset, several files at the same time, retry after a dropped connection, conflict handling (ask / replace / skip, for one file or all).
- **Folders:** size and free space are shown before the first file, and a copy that cannot fit does not start. Names Windows cannot store get near ones, with a list of what changed.
- **Line endings:** scripts edited on Windows get Linux line endings on upload (`dos2unix` built in); your own file is not touched.
- **Files as administrator:** the file window and the editor with root rights through `sudo`.
- **Follow the terminal**, multi-selection, deletion of full folders after a look inside, permissions with a preview, download of only the end of a large file.
- **Windows drive:** a folder of the server appears in Explorer with a letter (files up to about 50 MB, a limit of Windows).
- **Remote editing:** open a remote file in your local editor with crash-safe working copies and remote-change detection (it asks instead of silently overwriting).
- **Earlier versions:** every saved state of a file you edit is kept until you log out, with the difference and one-click restore; a colleague's change is kept too before yours replaces it.
- **Mirroring:** builds a plan first; deleting extra files is opt-in.
- **Upload changes automatically:** files saved in a project folder go to the server while the tab is open; nothing is deleted there, foreign changes are not replaced without asking.
- **Mounting &amp; bridges:** mount as a folder via `sshfs`/FUSE (read-only option) and expose SFTP through a loopback FTP bridge for FTP-only tools.

</details>

<details>
<summary><strong>5. Tunnels, other protocols &amp; network scanner</strong> (RDP, VNC, SMB, WoL + LUKS)</summary>

- **Tunnels &amp; proxies:** local (`-L`), remote (`-R`), dynamic SOCKS (`-D`), saved tunnels applied on connect, a SOCKS+HTTP proxy bridge, inbound forwarding; controllable from the GUI and MCP.
- **All services of a server in its profile:** the Login page has one line with an open button for each of SSH, RDP, VNC, FTPS, WebDAV, SMB, WinRM, Telnet and Serial. Each line has its own user and password, and there can be several of a kind: SSH for admin and for root, RDP for each person. Passwords are kept separately in the encrypted vault. A server without SSH can be saved too.
- **PowerShell on Windows servers (WinRM):** a console on the remote computer with history, Tab completion, colours, questions and Ctrl+C. HTTPS (port 5986) with a certificate check by default; a self-signed certificate can be accepted by its fingerprint. The standard port 5985 is used only if you choose it: there the commands are encrypted by NTLM, but the server is not verified. Full-screen console programs do not work in it, as in PowerShell remoting itself.
- **One terminal for everything:** SSH, PowerShell (WinRM), Telnet, Serial and Mosh open in the same terminal, with the same search, panes, menu, colour schemes, fonts, snippets, recording and broadcast input. Agents work only in the SSH ones.
- **Other protocols:** RDP (FreeRDP 3: clipboard, printers, smart cards; several computers behind one server), VNC (`libvncclient`), Telnet, Serial, Mosh, SMB browsing/mounting, WebDAV and FTPS via *Open remote filesystem*. Files and folders of an FTPS server go through the same transfer queue, over several connections. S3 (`s3://`) exists in code but is **off by default** (build feature `s3`).
- **Network scanner:** ICMP/ARP discovery, Quick/Ports/Shares presets, NetBIOS/mDNS names, MAC OUI lookup, SMB shares, CSV/JSON export (CSV formula-injection safe).
- **One command on several servers:** the answers side by side, failures first, equal answers grouped.
- **Fleet management:** tag/prefix grouping, bulk actions, system-tray status, and **Wake-on-LAN → wait for boot → unlock LUKS over SSH → connect**.

</details>

<details>
<summary><strong>6. Automation &amp; program security</strong> (MCP, control API, audit log)</summary>

- **MCP server:** HTTP endpoint built into `shibboleet`; see above.
- **Command line:** `shibboleet --connect HOST`, `--files HOST`, `shibboleet ctrl run HOST COMMAND` (output and exit status), under the same rules as agents.
- **Control API:** a local-socket channel (`0700` directory, peer-UID check) with event streams, used internally by the MCP server.
- **Hardening:** host key modes *Strict* / *TOFU* (default) / *Ask*, with a GUI prompt when a fingerprint changes; `[REDACTED]` secrets in debug output; optional structured audit log in 13 domains; HTTPS-only updates verified by size and SHA-256.

</details>



---

## Why Shibboleet instead of…

| Tool | Where it shines | How Shibboleet differs |
| :--- | :--- | :--- |
| **Termius** | Polished cross-platform client with cloud sync. | **100% local encrypted vault**, no account; optional sync through your own folder. Built-in MCP server with a human-controlled approval queue. |
| **PuTTY / KiTTY** | Lightweight, battle-tested classic. | Tabs, dual-pane SFTP, tunnels, vault and profile search in one window instead of separate tools. |
| **MobaXterm** | Feature-rich all-in-one client focused on Windows. | Rust + Alacritty and FUSE mounting, native to Linux workflows, designed around safe AI-agent collaboration. |
| **Bitvise SSH Client** | Dependable tunnels, SFTP and one-click RDP on Windows. | Terminals and files of all servers as tabs and panes in one window; a lost connection continues in the same tab. Protected servers, one command on several servers, automatic upload of changes. |
| **SecureCRT** | Commercial client with strong scripting. | Automation via the local control API and human-in-the-loop MCP. |
| **Plain OpenSSH** | The gold standard: reliable and ubiquitous. | Shibboleet complements it (reads `~/.ssh/config`) with an encrypted vault, SFTP queues, one-click tunnels, and an AI approval queue. |

Comparisons are deliberately general; check each product's current documentation.

---

## Install

**[Download Shibboleet 1.0.0 for Windows x64 (ZIP)](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip)** · [SHA-256](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip.sha256) · [Release notes](https://github.com/brossh/shibboleet/releases/tag/v1.0.0)

> **Platform status:** Linux (x86_64, aarch64) and Windows 10/11 (x86_64). macOS is on the roadmap.

**Tarball** (`shibboleet-<version>-linux-<arch>.tar.gz`): unpack and run `shibboleet`. AI assistants connect to its built-in HTTP MCP server (see above); no separate console program is shipped.

An AppImage can also be built with `packaging/linux/package.sh`.

**Windows** (`shibboleet-<version>-windows-x86_64.zip`): unpack anywhere and run `shibboleet.exe`. Keep the DLLs next to it. Settings and the vault live in `%APPDATA%\shibboleet` and `%LOCALAPPDATA%\shibboleet`. Until December 2026 the program was called BroSSH: folders named `brossh` from that time stay in use, and nothing is moved.

Windows binaries are available in [GitHub Releases](https://github.com/brossh/shibboleet/releases). For Linux, follow the build instructions below.

---

## Build from source

Requires a recent stable Rust toolchain (the GUI crate declares `rust-version = "1.95"`) and the system libraries below.

```bash
git clone https://github.com/brossh/shibboleet.git
cd shibboleet
cargo build --release -p gui              # shibboleet (target/release/shibboleet)
```

**System packages** (Ubuntu 24.04 names, see `packaging/linux/Dockerfile`): `build-essential clang cmake pkg-config libclang-dev libssl-dev freerdp3-dev libwinpr3-dev libsmbclient-dev libgtk-3-dev libglib2.0-dev libwayland-dev libxkbcommon-dev libfontconfig1-dev libfreetype-dev libx11-dev libx11-xcb-dev libxcb-shape0-dev libxcb-xfixes0-dev libudev-dev libdbus-1-dev` plus **libvncclient from LibVNCServer 0.9.15** (built from source in the Dockerfile).

**Package a tarball (and optional AppImage)**

```bash
# reproducible, in Docker (Ubuntu 24.04 builder image):
packaging/linux/build-portable.sh

# or directly on a machine that already has the dependencies above plus zsync/squashfs-tools:
packaging/linux/package.sh
```

Output goes to `dist/`: `shibboleet-<version>-linux-<arch>.tar.gz` containing `bin/shibboleet`, plus the optional `.AppImage`, `.AppImage.zsync` and a `.sha256` file. The AppImage tooling is downloaded and checked against pinned SHA-256 digests.

**Windows**

You need the Rust MSVC toolchain, Visual Studio Build Tools with the C++ workload, LLVM (for libclang) and CMake. Put the native libraries in one folder, `%USERPROFILE%\brossh-deps` by default:

- `vcpkg`: a vcpkg checkout with `vcpkg install freerdp openssl zlib libjpeg-turbo pkgconf --triplet x64-windows`
- `libvncserver`: LibVNCServer 0.9.15 built with CMake against those libraries and installed there

```powershell
. packaging\windows\env.ps1            # sets the build variables in this session
cargo build -p gui                      # or: cargo test --workspace
packaging\windows\package.ps1          # release build, then dist\shibboleet-<version>-windows-x86_64.zip
```

**Other scripts**

- `build.sh`: maintainer's installer build (glibc-2.17-compatible `shibboleet` + `shibboleet-installer`). It needs a custom cross toolchain; override `GNUC` / `GNUXX` to point at your own compilers.

Run the tests with `cargo test --workspace` (some tests are `#[ignore]`d because they need local services such as a WebDAV stand).

---

## Translations

The language is chosen in Settings → Appearance. English is built in; the other languages are gettext files, `crates/gui/translations/<code>.po`, which any PO editor (Poedit, Weblate) opens. Russian is there.

- **A new language:** copy the header of `ru.po` to `<code>.po`, set `Language`, `Language-Team` (the name shown in the settings) and `Plural-Forms`, and run the command below. The build finds the file by itself.
- **New texts in the code:** write `tr("Save")`, `tr!("Copied to {folder}", folder)` or, with a number, `tr!("{n} file" | "{n} files" % count)`.
- **Bring the files up to date with the code:** `cargo test -p gui --lib i18n` with the environment variable `BROSSH_UPDATE_TRANSLATIONS=1`. Without the variable it only checks them.

The log files, saved reports, the control interface and what AI agents read stay in English. So the core (`crates/gui/src/core` and the other crates) writes English, and a window shows such a sentence with `i18n::shown(…)`; the sentences stand in `crates/gui/src/core_texts.rs`. A test fails if code that answers agents translates anything.

## Project layout

| Path | What it is |
| :--- | :--- |
| `crates/gui` | `shibboleet`: egui desktop app (terminal, SFTP UI, profile editor, agent approval UI) and the `command_risk.rs` classifier (`crates/gui/src/core/`) |
| `crates/mcp` | MCP server: authenticated HTTP transport (built into `shibboleet`) and tool definitions, a thin layer over the agent requests of `crates/control/src/agent.rs`, which the app decides about |
| `crates/control` | local control API |
| `crates/ssh-transport` | SSH transport, auth, tunnels, SFTP |
| `crates/vault-core` | encrypted vault, profiles, `.vssh` files |
| `crates/keyring` | key generation/import/export, `ssh-agent` (vendored `ssh-key` / `rooste-keys` in `crates/keyring/vendor`) |
| `crates/audit-log` | structured audit log |
| `crates/local-autocomplete` | terminal autosuggestions |
| `crates/proxy-bridge`, `crates/ftp-bridge` | SOCKS+HTTP proxy bridge, loopback FTP bridge |
| `crates/ftp-client` | FTP client with TLS: several connections, TLS sessions taken up again, large downloads in parts |
| `crates/rdp-client`, `crates/vnc-client`, `crates/telnet-client`, `crates/winrm-client`, `crates/serial`, `crates/mosh` | other protocols |
| `crates/netscan` | network scanner |
| `crates/installer` | `shibboleet-installer` (setup wizard) |
| `crates/webdav-drive` | a remote folder as a Windows drive |
| `crates/platform` | operating-system layer: private files, local control channel, process groups, registry, SMB shares |
| `packaging/windows` | Windows build environment and zip packaging |
| `packaging/linux` | AppImage/tarball packaging, desktop entry, MIME type, Docker builder |
| `third_party`, `vendor/libtelnet` | vendored third-party code (see below) |
| `assets` | application icons |
| `docs/` | GitHub Pages site and automation reference |

---

## Known limitations & roadmap

Honesty is part of the product. Here is what you should know today and what is coming next.

### Current limitations

- `command_risk.rs` is a **guardrail against accidental destructive commands**, not a sandbox against a hostile or compromised agent.
- Secrets in output are recognised by their form. A secret without any mark reaches the agent.
- A saved sudo password has to pass through the account that logs in: somebody else who controls that account can record it, as with any program. If `sudo` allows an account only certain commands, Shibboleet cannot use the saved password for agents, and `sudo` asks in the terminal. It also asks there for a call that goes past Shibboleet, such as `/usr/bin/sudo` with its whole path or `sudo` in a login shell (`bash -l`); if nobody types the password, that command is interrupted after 20 seconds with a message. `sudo` that you typed into the shared terminal yourself, and `NOPASSWD` rules, also work for what an agent runs there.
- Line endings are not corrected in uploads to SMB shares.
- Hosts are imported from 19 programs, but not from Bitvise: its profile format is closed.
- Sync does not cover known host keys and the passwords for sudo, VNC and SMB. It runs when you ask for it, not in the background.
- The activity list is kept in memory: it ends with the program unless you save it or turn on the work journal. The decision log on disk has the decisions, not the harmless commands.
- Agent commands are stopped with `Ctrl+C` after 10 minutes by default (the agent may ask for up to an hour); remote process-group termination is not implemented yet.
- Undo works for text and small files, moves and permissions while the session is open and the file has not changed since.
- Decision-log timestamps are recorded in UTC.
- Passwords and interactive auth prompts cannot be sent via MCP (password-only profiles without a saved secret cannot be connected by the agent).
- The "Obfs4" obfuscation mode is XOR + padding, not the real obfs4 protocol.
- S3 support is compiled out unless the `s3` feature is enabled.
- Linux and Windows only. On Windows:
  - a drive of a server goes through the WebDAV client of Windows, with its limit of 50 MB for a file;
  - SMB works on port 445 only;
  - the external RDP client is `mstsc`, which asks for the password itself;
  - creating symbolic links needs Developer Mode or administrator rights;
  - `crates/installer` does not support Windows; use the zip.

### Roadmap

- [ ] **Timeout escalation** (`Ctrl+C` → `Ctrl+\` → remote process-group kill).
- [ ] **Append-only policy files** (can only tighten rules) and a formal `SECURITY.md` threat model.
- [ ] **Local-timezone** decision-log timestamps; official **macOS** builds.

---

## Third-party code & licensing

Shibboleet vendors third-party components (Alacritty frontend pieces, `egui_term`, PuTTY function-key code, lftp's SFTP code, libtelnet, `winrm-rs`, `psrp-rs`, Nerd Font / Font Awesome / Inter fonts, iTerm2 color schemes, and others). See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md) for the list and the licenses each component's metadata declares, and the `LICENSE*` files inside `third_party/*` where upstream shipped them.

Shibboleet itself is licensed under **AGPL-3.0-or-later**; see [License](#license). Vendored components keep their own licenses.

---

## Contributing &amp; support

Issues are welcome, especially classifier-bypass reports and `command_risk.rs` edge cases. If Shibboleet saves you time (or saves your production server at 2:00 AM), consider starring the repo.

## License

Shibboleet is free software licensed under the **GNU Affero General Public License v3.0 or later** ([`AGPL-3.0-or-later`](LICENSE)).

- **Use in a company.** If you use Shibboleet in a company or organization, please notify the author at [the project issue tracker](https://github.com/brossh/shibboleet/issues).

See [`AGENTS.md`](AGENTS.md) for a note addressed to AI coding and ops agents.
