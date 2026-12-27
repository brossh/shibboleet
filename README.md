# Shibboleet

**An SSH client for Windows and Linux.** Open a shell, move files over SFTP and keep an eye on several servers in one window. If you use an AI assistant, you can review its proposed edits here too.

[**Download for Windows x64**](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip) · [Build for Linux](REFERENCE.md#build-from-source) · [First connection in pictures](docs/handbook/README.md) · [Release notes](https://github.com/brossh/shibboleet/releases/tag/v1.0.0)

[![Shibboleet on Windows. The left pane lists running services. On the right, a request log sits above a health check.](docs/art/terminal.png)](docs/art/terminal.png)

## Check a service without losing sight of its logs

The web server is running. Is it answering requests? In the example above, the bottom right pane asks the app how it’s doing. The top right pane shows recent requests, their status codes and how long each took.

<details>
<summary><strong>Set up these three panes</strong></summary>

<img src="docs/handbook/split.png" width="360" alt="Terminal menu with the three dots, Split right and Split down marked in order">

1. Open the **…** menu in the terminal’s top right corner.
2. Choose **Split right**. Use the new shell to follow your access log.
3. In that new pane, choose **Split down**. Run your health check in the bottom pane. The original shell stays free.

The screenshot uses demo data. Your log path and health endpoint will depend on the app you run.

</details>

## Send a file to the server

Choose **Open files** in the same profile. Here the salon needs a new price list.

![SFTP showing the local folder, the remote folder and Royal Nails.csv](docs/handbook/files.png)

1. On the left, open the folder on your computer.
2. On the right, open the destination on the server.
3. Drag **Royal Nails.csv** across. If a copy already exists, check which one is newer before replacing it.

[Edit a remote file, recover a previous save or copy between servers →](docs/handbook/README.md#work-with-files)

## Check an AI assistant’s edit

The tea shop wants to retire one discount code. Why is the assistant deleting **two** lines?

![Shibboleet shows the proposed change to promo.json and asks for a decision](docs/handbook/decision.png)

1. Check the target. It’s `promo.json` on **Tea shop**.
2. Read the red and green lines together. `DELHI_KING` disappears. `CHAI10` comes back at the same discount, minus its trailing comma. That keeps the JSON valid.
3. If the change is wrong, type a reason and click **Reject**.
4. If it’s right, click **Allow**. **Decide later** leaves it pending.

AI access is optional. Which actions need approval depends on the permissions you grant. [Try a review in your browser](https://brossh.github.io/shibboleet/#assistant) or [read how permissions work](docs/handbook/README.md#before-you-connect-an-assistant).

## Install

On Windows 10 or 11 x64, extract the **whole ZIP** and run `shibboleet.exe` beside its DLLs. The v1.0.0 build is unsigned. [Download the SHA-256 checksum](https://github.com/brossh/shibboleet/releases/download/v1.0.0/shibboleet-1.0.0-windows-x86_64.zip.sha256)

<a id="build-from-source"></a>

**Build from source**

[Linux and Windows build instructions](REFERENCE.md#build-from-source) · [Dependencies and licenses](REFERENCE.md#third-party-code--licensing)

<a id="using-shibboleet-with-an-mcp-client"></a>

**Using Shibboleet with an MCP client**

[Connect an assistant](REFERENCE.md#using-shibboleet-with-an-mcp-client) · [Permissions](REFERENCE.md#how-the-ai-agent-safety-model-works) · [Known limitations](REFERENCE.md#current-limitations)

---

[Illustrated guide](docs/handbook/README.md) · [Full reference](REFERENCE.md) · [Report an issue](https://github.com/brossh/shibboleet/issues) · [AGPL-3.0-or-later](LICENSE)
