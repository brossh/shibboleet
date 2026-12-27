# Five AutoIt recipes

[The Shibboleet Book](README.md)  /  Chapter 14 of 19

Adapt these five scripts to your own profiles. Keep them beside `Shiba.au3` and share the common startup code. See [Automate Shibboleet with AutoIt](13-autoit.md) for the library and prerequisites.

## Shared setup

Save this as `start.au3`.

```autoit
#include-once
#include "Shiba.au3"

; Find Shibboleet and wait for the user to unlock it
Func Start()
    If Not _Shiba_AttachProgram(ProcessExists("shibboleet.exe")) Then Fail("Shibboleet is not running")
    If Not _Shiba_WaitUnlocked() Then Fail("Vault still locked")
EndFunc

; Sign in and call the user if a question needs answering
Func Enter($name)
    Local $before = _Shiba_TerminalList()
    Local $pane = _Shiba_Connect($name)
    If @error = 15 Then
        MsgBox(48, $name, "Answer the prompt in Shibboleet, then press OK")
        $pane = _Shiba_WaitTerminal($before, 120000)
    EndIf
    If Not IsArray($pane) Then Fail($name & ": sign-in failed. " & _Shiba_Problems())
    Return $pane
EndFunc

Func Fail($text)
    MsgBox(16, "Script stopped", $text)
    Exit 1
EndFunc
```

## 1. Morning rounds

Visit each server, check disk use and append a row to a spreadsheet. After a month you have the data for a graph.

```autoit
#include "start.au3"

Local $servers[2] = ["Shop", "Backups"]
Local $table = @ScriptDir & "\rounds.csv"

Start()
Local $file = FileOpen($table, 1 + 128)   ; append, UTF-8
For $name In $servers
    Local $pane = Enter($name), $status
    Local $used = _Shiba_TerminalRun($pane[0], $pane[1], "df --output=pcent / | tail -1", $status, 30000, "sh")
    If @error Or $status <> 0 Then $used = "no response"
    FileWriteLine($file, @YEAR & "-" & @MON & "-" & @MDAY & ";" & $name & ";" & StringStripWS($used, 3))
    _Shiba_TerminalClose($pane[0], $pane[1])
Next
FileClose($file)
MsgBox(64, "Morning rounds", "Done, see " & $table)
```

Double-click the CSV to open it in Excel.

## 2. Publish a website

Upload three files and check that the site still responds. This example overwrites matching names. Check both folders first.

```autoit
#include "start.au3"

Local $files[3] = ["index.html", "sale.html", "robots.txt"]

Start()
Local $window = _Shiba_FilesOpen("Shop")
If @error Then Fail("Could not open files. " & _Shiba_Problems())
If Not _Shiba_FolderOpen($window[0], $window[1], "C:\Site") Then Fail("Folder not found at C:\Site")
If Not _Shiba_FolderOpen($window[0], $window[2], "/srv/site") Then Fail("Folder not found at /srv/site")
_Shiba_FileIfExists($window[0], $window[1], "overwrite")

For $name In $files
    _Shiba_FileUpload($window[0], $name)
    If @error Then Fail($name & " failed to upload: " & _Shiba_ErrorText(@error))
Next

Local $pane = Enter("Shop"), $status
Local $code = _Shiba_TerminalRun($pane[0], $pane[1], "curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1/", $status, 30000, "sh")
If $code = "200" Then
    MsgBox(64, "Site", "Published. The site is responding")
Else
    MsgBox(48, "Site", "Files uploaded. The site returned: " & $code)
EndIf
```

## 3. Forty servers from a spreadsheet

Use a script when you need profiles with tags and extra settings. This one enables reconnect. To add a tunnel, use the example in [Automate Shibboleet with AutoIt](13-autoit.md) before saving. For addresses alone, the importer in [Server profiles](11-profiles.md) is faster.

Save one server per line in a UTF-8 file named `servers.csv`.

```text
Register 1;10.0.1.11;kassa;Shops
Register 2;10.0.1.12;kassa;Shops
```

```autoit
#include "start.au3"

Start()
Local $rows = FileReadToArray(@ScriptDir & "\servers.csv")
If @error Then Fail("CSV not found")

For $row In $rows
    Local $part = StringSplit($row, ";", 2)   ; [0] name, [1] address, [2] user, [3] tag
    If UBound($part) < 4 Then ContinueLoop
    If _Shiba_ProfileExists($part[0]) Then ContinueLoop
    If Not _Shiba_ProfileCreate($part[0], $part[1], $part[2]) Then Fail($part[0] & ": " & _Shiba_Problems())
    _Shiba_OptionSet("options.reconnect", True)
    _Shiba_ProfileSave()
    _Shiba_ProfileTag($part[0], $part[3])
Next
MsgBox(64, "Servers", "Done")
```

Run it again whenever you add rows. Existing profiles are skipped.

## 4. Watch a log

Watch the shop log and beep when a new error appears.

```autoit
#include "start.au3"

Start()
Local $pane = Enter("Shop")
_Shiba_TerminalShare($pane[0], $pane[1])
_Shiba_TerminalType($pane[0], $pane[1], "clear; tail -n 0 -f /var/log/shop/app.log", True)

_Shiba_WaitText($pane[0], $pane[1], "ERROR", 3600000)   ; wait up to an hour
Local $found = Not @error

_Shiba_TerminalKey($pane[0], $pane[1], "^c")
_Shiba_TerminalShare($pane[0], $pane[1], False)
If $found Then
    Beep(800, 600)
    MsgBox(48, "Shop", "Error in the log. Check the terminal")
EndIf
```

`tail -n 0` starts with new entries, so yesterday’s error won’t set it off.

## 5. Fetch the latest backup

Ask the server for the newest entry in a folder of backup files and download it.

```autoit
#include "start.au3"

Start()
Local $pane = Enter("Backups"), $status
Local $name = _Shiba_TerminalRun($pane[0], $pane[1], "ls -t /srv/backups | head -1", $status, 30000, "sh")
$name = StringStripWS($name, 3)
If $name = "" Then Fail("The folder is empty")

Local $window = _Shiba_FilesOpen("Backups")
If @error Then Fail("Could not open files")
If Not _Shiba_FolderOpen($window[0], $window[1], "D:\Backups") Then Fail("Folder not found at D:\Backups")
If Not _Shiba_FolderOpen($window[0], $window[2], "/srv/backups") Then Fail("Remote folder not found")

_Shiba_FileDownload($window[0], $name, 3600000)   ; large file, wait up to an hour
If @error Then Fail($name & ": " & _Shiba_ErrorText(@error))
MsgBox(64, "Backups", $name & " downloaded
")
```

## Run on a schedule

In Windows Task Scheduler choose `AutoIt3.exe` as the program and supply the quoted path to your script as its argument.

- Sign in to Windows and leave the desktop unlocked while the script runs.
- Start Shibboleet and unlock its vault.
- Choose **Run only when user is logged on**.

This won’t run overnight on a locked computer. For unattended overnight jobs use the server’s own scheduler, such as `cron`.

---

[← Automate Shibboleet with AutoIt](13-autoit.md) · [Contents](README.md) · [Remote desktops and Windows →](15-desktops.md)
