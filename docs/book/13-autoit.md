# Automate Shibboleet with AutoIt

[The Shibboleet Book](README.md)  /  Chapter 13 of 19

Every morning you open six servers, check free disk space and copy the numbers into a spreadsheet. After a month you start doing it in your sleep. Give the job to a script.

AutoIt is a small, free scripting language for Windows that can press buttons in other applications. Clicking at fixed coordinates breaks as soon as the window moves. Shibboleet gives each control a name, so you can ask for it by name instead.

This is a long chapter. Run the first script, then come back as needed. For complete recipes see [Five AutoIt recipes](14-recipes.md).

## What you need

1. [AutoIt v3](https://www.autoitscript.com/) and its SciTE editor. F5 runs the current script.
2. The [AutoIt library](../../automation/autoit). Copy `Shiba.au3` and its neighbouring `shiba` folder into your scripts directory.
3. Shibboleet running with the vault unlocked.

An AutoIt script is a text file ending in `.au3`. For non-ASCII names such as the Russian name for Shop, choose **File → Encoding → UTF-8 with BOM** in SciTE to avoid garbled text. Keep filenames in plain ASCII because some AutoIt tools struggle with Cyrillic paths.

## Your first script

Save this as `first.au3` next to `Shiba.au3`. Replace `Shop` with the name of a test profile you can sign in to.

```autoit
#include "Shiba.au3"

; Find the running instance of Shibboleet
If Not _Shiba_AttachProgram(ProcessExists("shibboleet.exe")) Then
    MsgBox(16, "Script", "Shibboleet is not running")
    Exit 1
EndIf

; Wait for the user to enter the master password
If Not _Shiba_WaitUnlocked() Then Exit 1

; Open a terminal
Local $pane = _Shiba_Connect("Shop")
If @error Then
    MsgBox(16, "Script", "Sign-in failed: " & _Shiba_Problems())
    Exit 2
EndIf

; Run the command and show its output
Local $status
Local $text = _Shiba_TerminalRun($pane[0], $pane[1], "uptime", $status, 30000, "sh")
MsgBox(64, "Shop, exit code " & $status, $text)
```

Press F5 and take your hand off the mouse. The pointer selects the server, clicks **Open terminal**, types the command and brings up the result.

[![From connection to result](images/13-01-from-connection-to-result.png)](images/13-01-from-connection-to-result.png)

1. `_Shiba_Connect("Shop")` finds the profile and opens a terminal.
2. It waits for a pane and returns its identifiers.
3. `_Shiba_TerminalRun(…)` types the command, waits for completion and returns the output.

> [!WARNING]
> **That’s your real mouse.** Leave the mouse and keyboard alone while the script runs. It can’t work on a locked desktop.

Where’s the password? The library refuses to type one. A person enters the master password and Shibboleet gets the server password from the vault. You can show a colleague the script without handing over your password.

## How names work

Here’s the login form with automation names in place of descriptions.

[![Login controls](images/13-02-login-controls.png)](images/13-02-login-controls.png)

1. `login.address`
2. `login.name`
3. `login.ssh.user`
4. `login.ssh.auth`
5. `login.ssh.password` is secret. Scripts can neither read nor fill it.
6. `login.save`
7. `login.connect`

Read left to right. Page, row, field. So `login.ssh.user` means Login, SSH, User. Names stay the same across interface languages and window sizes.

[![Main window controls](images/13-03-main-window-controls.png)](images/13-03-main-window-controls.png)

1. `profiles.search`
2. `profiles.new`
3. `profiles.item.KEY` with a dynamic key
4. `workspace.editor`
5. `tabs.options`
6. `header.tools`
7. `status.connection`
8. `app.status.log_preview.log`

Repeated controls carry a number or key. `session.1.terminal.1.surface` is the first pane of the first session. A server row has a dynamic `KEY`. Never hard-code it. Look up the server by name.

```autoit
Local $row = _Shiba_Find("profiles.item.", "Shop")
```

### Find a button’s name

See the [name catalogue](../AUTOMATION-NAMES.md), or ask Shibboleet directly. Open the window you want and run this.

```autoit
#include "Shiba.au3"
If Not _Shiba_AttachProgram(ProcessExists("shibboleet.exe")) Then Exit 1

Local $all = _Shiba_Elements()
For $i = 1 To $all[0][0]
    ; automation name | visible label | can be pressed
    ConsoleWrite($all[$i][0] & " | " & $all[$i][1] & " | " & $all[$i][3] & @CRLF)
Next
```

The lower pane in SciTE lists the current screen. Cyrillic labels may show question marks. The identifiers still work.

## Two ways to press a button

Use a dedicated function when you can. `_Shiba_Connect` finds the server, scrolls it into view, presses the button and waits for a terminal. Otherwise start with these two general helpers.

```autoit
_Shiba_Press("header.settings")          ; wait for the button, scroll to it and press it
_Shiba_Fill("login.address", "10.0.0.5") ; fill the field
```

`_Shiba_Fill` accepts text for a field, `True` or `False` for a checkbox, a number for a slider and the final segment of an item’s name for a list.

Use `_Shiba_Menu` to open a menu and choose an item.

```autoit
_Shiba_Menu("header.tools", "menu.workspaces")
```

`_Shiba_Click` exists too, but it doesn’t wait. That’s a common source of “sometimes it works”. Prefer `_Shiba_Press`.

## Terminals

### Run a command and capture the result

```autoit
Local $status
Local $text = _Shiba_TerminalRun($pane[0], $pane[1], "df -h /", $status, 30000, "sh")
```

The arguments are session ID, pane ID, command, variable to receive the exit code, timeout in milliseconds and remote shell. Use `"sh"` for Linux and `"powershell"` for Windows.

Zero normally means success. Any other exit code deserves a look. The library prints short markers around the command and waits for the second one to appear. You’ll see them in the terminal. With the shell integration from [Life in the terminal](03-terminal.md) you can omit the final `"sh"` and dispense with the markers.

### Who can read the screen?

[![Terminal sharing](images/13-04-terminal-sharing.png)](images/13-04-terminal-sharing.png)

1. **Allow UIA to read this pane** lets other programs read the terminal. The library turns it on temporarily for the command.

Normally other programs can’t read the terminal through this interface. `_Shiba_TerminalRun` enables sharing while it runs, then disables it. During that interval other programs on your computer can read the pane too.

For a long batch, save time by enabling it once. Turn it off afterwards.

```autoit
_Shiba_TerminalShare($pane[0], $pane[1])         ; enable sharing
; … twenty commands …
_Shiba_TerminalShare($pane[0], $pane[1], False)  ; disable sharing again
```

### Wait for a word to appear

A live log never finishes. `_Shiba_TerminalRun` would sit there until timeout. Type the command, then wait for the text you want.

```autoit
_Shiba_TerminalShare($pane[0], $pane[1])
_Shiba_TerminalType($pane[0], $pane[1], "tail -f /var/log/shop/app.log", True)
Local $screen = _Shiba_WaitText($pane[0], $pane[1], "ERROR", 600000)   ; up to ten minutes
If Not @error Then MsgBox(48, "Shop", "Error in the log")
_Shiba_TerminalKey($pane[0], $pane[1], "^c")     ; Ctrl+C, stop
```

The final `True` in `_Shiba_TerminalType` presses Enter. Turn sharing off again when you’re finished.

### More terminal helpers

|Function|Action|
|---|---|
|`_Shiba_TerminalSplit`|Split a pane and return the new ID|
|`_Shiba_TerminalFind`|Find text|
|`_Shiba_TerminalSnippet`|Insert a saved command by name|
|`_Shiba_TerminalMenu`|Choose a pane menu item|
|`_Shiba_TerminalContext`|Choose a right-click action|
|`_Shiba_TerminalClose`|Close the pane|

## Files

```autoit
Local $files = _Shiba_FilesOpen("Shop")   ; [0] session, [1] left pane, [2] right pane
_Shiba_FolderOpen($files[0], $files[1], "C:\Site")
_Shiba_FolderOpen($files[0], $files[2], "/srv/site")
_Shiba_FileUpload($files[0], "index.html")
If @error Then ConsoleWrite(_Shiba_ErrorText(@error) & @CRLF)
```

`_Shiba_FileUpload` goes left to right. `_Shiba_FileDownload` goes right to left. Both wait for completion. An existing name can trigger a human prompt and error 15. If you intend to overwrite without prompting, set the policy **before** the upload.

```autoit
_Shiba_FileIfExists($files[0], $files[1], "overwrite")
```

## Profiles and settings

Here’s a new server with automatic reconnect, a tunnel and a tag.

```autoit
_Shiba_ProfileCreate("Warehouse", "sklad.example.com", "store")
_Shiba_OptionSet("options.reconnect", True)
_Shiba_TunnelAdd("local", 8080, "127.0.0.1:80")
_Shiba_ProfileSave()
_Shiba_ProfileTag("Warehouse", "Office")
```

A person supplies the password when asked. With a configured key you might skip that step. Change application settings like this.

```autoit
_Shiba_SettingsOpen("general")
_Shiba_SettingSet("settings_dialogs.fields.parallel_transfers", 4)
_Shiba_SettingsSave()
```

## One command across several servers

```autoit
Local $servers[2] = ["Shop", "Backups"]
Local $answers = _Shiba_RunMany($servers, "uptime -p")
For $i = 1 To $answers[0][0]
    ConsoleWrite($answers[$i][0] & ": " & $answers[$i][2] & @CRLF)
Next
```

Connect to those servers first. Identical replies share a row listing all servers that returned that answer.

## When something goes wrong

Nearly every function sets `@error`. Zero means success. Read it immediately because the next call replaces it.

|@error|Meaning|What to do|
|---|---|---|
|1|Window missing|Is Shibboleet running?|
|2|Invalid argument|Check the function signature|
|3|Control missing|Check its name and open the right window|
|4|Timeout|Allow more time|
|5|Another window covers Shibboleet|Leave the desktop alone|
|6|Rejected value or secret field|Let a person enter secrets|
|7|Windows didn’t respond|Retry|
|8|Terminal reading disabled|Use `_Shiba_TerminalShare`|
|9|Command unfinished or markers missing|Add `"sh"`|
|10|Full-screen app such as `vim`|Exit that app|
|11, 12|Too much output|Request less, for example `tail -50`|
|13|Missed a reply|Take the new number from `@extended`|
|14|Control isn’t a checkbox|Check the name|
|15|**A person must answer**|See below|
|16|Button disabled|Check for missing fields|

Two helpers for investigating failures follow.

```autoit
ConsoleWrite(_Shiba_ErrorText(@error) & @CRLF)   ; error message in English
ConsoleWrite(_Shiba_Problems() & @CRLF)          ; red messages on screen
```

### Error 15 means someone needs you

[![Human decisions](images/13-05-human-decisions.png)](images/13-05-human-decisions.png)

1. A `host_key` prompt returns `@error = 15` and `@extended = 1`.
2. A `command` prompt leaves the risky command to a person.

By design the script stops at a dangerous command, an unverified server or an agent approval request. Call `_Shiba_Question()` to find out why.

|Reply|Question|
|---|---|
|`host_key`|Unknown server|
|`host_key_changed`|Host key changed|
|`password`, `key_password`|Password prompt|
|`command`, `run_many`, `way_back`|Risky command or rollback decision|
|`transfer`|File exists|
|`agent`|Assistant request|
|`unsaved`, `logout`, `delete`, `paste`, `confirm`|Ordinary confirmation|

A considerate script asks for help and waits.

```autoit
Local $before = _Shiba_TerminalList()
Local $pane = _Shiba_Connect("Warehouse")
If @error = 15 Then
    MsgBox(48, "Help needed", "Answer the prompt in Shibboleet, then press OK")
    $pane = _Shiba_WaitTerminal($before, 120000)
EndIf
```

There’s one exception. If you obtained the expected fingerprint in advance through a trusted channel, the script can compare it.

```autoit
_Shiba_HostKeyAccept("SHA256:…")   ; reject any other key
```

## Library map

`Shiba.au3` includes all fifteen modules in the `shiba` directory.

|Module|Handles|Start with|
|---|---|---|
|Window|Current window|`_Shiba_ErrorText`|
|Element|Screen elements|`_Shiba_Elements`, `_Shiba_Find`, `_Shiba_GetValue`|
|Input|Mouse and keyboard|`_Shiba_Key`, `_Shiba_DragTo`|
|Action|Press and fill controls|`_Shiba_Press`, `_Shiba_Fill`, `_Shiba_Menu`|
|App|Launch, logs and exit|`_Shiba_Start`, `_Shiba_LogWait`, `_Shiba_Exit`|
|Profiles|Profile list|`_Shiba_ProfileCreate`, `_Shiba_ProfileSelect`|
|Login|Login page|`_Shiba_Connect`, `_Shiba_ServiceAdd`|
|Editor|Other profile pages|`_Shiba_OptionSet`, `_Shiba_TunnelAdd`|
|Terminal|Terminal panes|`_Shiba_TerminalRun`|
|Files|File browser|`_Shiba_FilesOpen`, `_Shiba_FileUpload`|
|Workspace|Tabs and workspaces|`_Shiba_TabList`, `_Shiba_WorkspaceOpen`|
|Settings|Application settings|`_Shiba_SettingSet`, `_Shiba_SnippetSet`|
|Keys|Keys|`_Shiba_KeyGenerate`|
|Tools|Tools|`_Shiba_RunMany`, `_Shiba_ScanStart`|
|Desktop|RDP and VNC screens|`_Shiba_DesktopWait`, `_Shiba_DesktopClick`|

Find roughly two hundred functions in the [full function reference](../../automation/autoit/FUNCTIONS.md).

## What a script cannot do

- Read or fill a password, token or secret through the library.
- Click **Allow** on an assistant’s card.
- Bypass a dangerous-command confirmation.
- Read text on an RDP or VNC desktop. It’s a picture that the script can click.

## Lessons learned the hard way

- Avoid precautionary `Sleep(5000)` calls. The helpers already wait for what they need.
- Keep session IDs exactly as returned. Some exceed AutoIt’s numeric precision.
- Try your script on a disposable test server first.
- Log what the script did. Tomorrow morning you’ll thank yourself.
- Put commands meant for other people’s servers near the top of the file where reviewers can find them.

---

[← Profile settings](12-profile-settings.md) · [Contents](README.md) · [Five AutoIt recipes →](14-recipes.md)
