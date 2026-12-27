# The Shibboleet Book

[Shibboleet](../../README.md) · [Watch the demo](https://www.youtube.com/watch?v=b4FFUiFR2oI) · [Quick start](../handbook/README.md) · [Technical reference](../../REFERENCE.md)

Shibboleet is for people with servers to look after. Open a shell, carry files back and forth, keep passwords in a vault and give an AI assistant a job with limits you choose.

[Jump to the chapter list](#chapters) or read straight through. Match red numbers to the English list below each picture. On multi-frame pages the list follows the frames in order. The original screenshots are in Russian. The captions give you the English controls and explain what happens when you use them.

[![The main window](images/00-01-the-main-window.png)](images/00-01-the-main-window.png)

1. Find a server in the profile list.
2. The first tab is always **Profile editor**. Terminals, files and other tabs follow.
3. Settings for the selected server. You’ll use **Login** most often.
4. The **Tools**, **Profile** and **Settings** menus.
5. Open **Log** to see what happened and what went wrong.
6. Count the connected servers.
7. Check agent access, see what agents are doing or pause them all.

## Chapters

### Your first session

- **01** · [First launch](01-first-launch.md) — Vault and main window
- **02** · [Connect to a server](02-connect.md) — Sign in and verify the host key
- **03** · [Life in the terminal](03-terminal.md) — Split panes, search, repeat commands and reconnect
- **04** · [SSH keys instead of passwords](04-ssh-keys.md) — Create, install and test a key pair

### Files and backups

- **05** · [Files over SFTP](05-sftp.md) — Compare folders, upload and edit in place
- **06** · [Copy between servers](06-between-servers.md) — Move files without staging them on disk
- **07** · [File permissions and transfer details](07-file-details.md) — Permissions, line endings and the queue

### AI assistants and safeguards

- **08** · [An AI assistant on your server](08-ai-assistant.md) — Issue a token and review live requests
- **09** · [What an assistant may do](09-permissions.md) — Set access limits and read the activity log
- **10** · [Keeping a way back in](10-safeguards.md) — Protect production, arrange rollback and use sudo

### Managing servers

- **11** · [Server profiles](11-profiles.md) — Import, group and share your server list
- **12** · [Profile settings](12-profile-settings.md) — Tunnels, proxies, inheritance and boot options

### Windows automation

- **13** · [Automate Shibboleet with AutoIt](13-autoit.md) — Control the Windows interface by name
- **14** · [Five AutoIt recipes](14-recipes.md) — Five scripts to adapt

### Desktops, tools and help

- **15** · [Remote desktops and Windows](15-desktops.md) — VNC, RDP and WinRM
- **16** · [Tools](16-tools.md) — Monitor servers and save a workspace
- **17** · [Application settings](17-settings.md) — Choose useful defaults
- **18** · [Troubleshooting](18-troubleshooting.md) — Resolve common connection and transfer problems
- **19** · [Glossary](19-glossary.md) — Look up an unfamiliar term

## About the screenshots

Two Linux machines played the parts of **Shop** (Магазин), a fictional tea shop’s website, and **Backups** (Копии), where its backups live. We ran the sessions on real test machines on the same computer. That explains the unusual loopback addresses `127.0.0.21` and `127.0.0.22`. Substitute your own server names and addresses throughout, including in the scripts.

---

[First launch →](01-first-launch.md)
