#include "Fixture.au3"
Begin("connect")
; Windows and single controls.
Ok(_Shiba_Activate(), "to the front")
Local $all = _Shiba_Windows($fixture)
Ok($all[0] = 1 And _Shiba_AttachProgram($fixture), "find the program again")
Ok(_Shiba_AttachTo("header.tools"), "find the window with a control")
_Shiba_AttachTo("no.such.control")
Ok(@error = 3 And _Shiba_Window() = $window, "an unknown control changes nothing")
Ok(_Shiba_WaitUnlocked(1000), "the vault is open")
Ok(_Shiba_NewProfile() And _Shiba_WaitDescribed("login.address"), "new profile")
Local $form[2][2] = [["login.address", "form.invalid"], ["login.ssh.user", "dora"]]
Ok(_Shiba_FillForm($form), "fill in a form")
Ok(_Shiba_WaitValue("login.ssh.user", "dora", 1000), "wait for a value")
Ok(_Shiba_WaitEnabled("login.save", 1000), "wait for a button")
Ok(_Shiba_Show("login.add.serial"), "bring on screen")
Ok(StringInStr(_Shiba_PageText(), "SSH"), "text of the page")
Ok(_Shiba_ProfileDiscard(), "discard")
Ok(_Shiba_ProfileMenu("local server", "menu.park_list.organize", "menu.park_list.edit_tag") And _Shiba_WaitElement("profiles.tag"), "menu in a menu")
_Shiba_Key("{ESC}")
_Shiba_Key("{ESC}")
Ok(_Shiba_WaitGone("profiles.tag"), "menus closed")
_Shiba_Menu("header.tools", "menu.nothing")
Ok(@error <> 0 And Not _Shiba_IsAvailable("menu.run_many"), "an unknown entry leaves no menu open")
Ok(_Shiba_SettingShow("settings.ui_size") And _Shiba_SettingsCancel(), "show a preference")
; Log and messages.
Ok(_Shiba_LogWait("Shibboleet", 3000) <> "", "wait for a line of the log")
_Shiba_LogWait("never written", 500)
Refused(4, "a line that does not come")
Ok(_Shiba_BannerClose() = "" And @error = 0, "no banner is fine too")
; Snippets and the palette.
Ok(_Shiba_SnippetSet("greet", "echo hello-from-a-snippet"), "add a snippet")
Ok(_Shiba_SnippetSet("spare", "true"), "one more")
Ok(_Shiba_SnippetSet("spare", "false"), "change it")
Local $list = _Shiba_SnippetList()
Ok($list[0][0] = 2 And _Shiba_SettingsCancel(), "two snippets")
Ok(_Shiba_SnippetRemove("spare"), "remove one")
Local $pane = ConnectFirst("local server"), $status
Ok(_Shiba_TerminalRun($pane[0], $pane[1], "echo ready", $status, 15000, "sh") == "ready", "the shell answers")
_Shiba_TerminalRead($pane[0], $pane[1])
Refused(8, "the pane is private again after a command")
Ok(_Shiba_TerminalShare($pane[0], $pane[1]), "allow reading")
Ok(_Shiba_TerminalSnippet($pane[0], $pane[1], "greet"), "type a snippet")
Sleep(500)
Ok(_Shiba_TerminalFocus($pane[0], $pane[1]) And _Shiba_TerminalKey($pane[0], $pane[1], "{ENTER}"), "enter")
Ok(_Shiba_WaitText($pane[0], $pane[1], @LF & "hello-from-a-snippet", 5000), "it ran")
_Shiba_TerminalSnippet($pane[0], $pane[1], "nothing")
Refused(3, "an unknown snippet")
Ok(_Shiba_TerminalPalette($pane[0], $pane[1], "search"), "a command of the palette")
Ok(_Shiba_TerminalFindClose($pane[0], $pane[1]), "it opened the search")
; Files, the rest.
Local $panes = _Shiba_FilesOpen("local server")
Ok(IsArray($panes), "open files")
Local $s = $panes[0], $folder = @TempDir & "\shiba-basics-" & @AutoItPID
DirCreate($folder)
FileWrite($folder & "\one.txt", "1")
FileWrite($folder & "\two.log", "2")
OnAutoItExitRegister("Clean")
Local $again = _Shiba_FilePanes()
Ok(IsArray($again), "panes on screen")
Ok(_Shiba_FolderOpen($s, $panes[1], $folder) And _Shiba_FolderError($s, $panes[1]) = "", "folder without an error")
Ok(_Shiba_FileFilter($s, $panes[1], "two"), "filter")
Sleep(300)
Ok(_Shiba_List("session." & $s & ".files." & $panes[1] & ".item.")[0] = 1 And _Shiba_FileFilter($s, $panes[1], ""), "one file")
FileWrite($folder & "\three.txt", "3")
Ok(_Shiba_FolderRefresh($s, $panes[1]) And _Shiba_FileReady($s, $panes[1]) And _Shiba_FileWait($s, $panes[1], "three.txt"), "read again")
Ok(_Shiba_FileSend($s, $panes[1], "three.txt") <> "", "send")
Ok(_Shiba_FileChoose($s, $panes[2], "three.txt") And _Shiba_FileMenu($s, "remote", "new_folder"), "menu of the files")
_Shiba_Key("{ESC}")
_Shiba_Problems()
Ok(@error = 0, "problems are readable")
; Connections without a profile. This script is the Telnet server.
TCPStartup()
Local $listen = TCPListen("127.0.0.1", 0)
Local $port = 0
For $try = 42000 To 42100
    If $listen > 0 Then TCPCloseSocket($listen)
    $listen = TCPListen("127.0.0.1", $try)
    If $listen > 0 Then
        $port = $try
        ExitLoop
    EndIf
Next
Ok($port, "a port for the check")
$pane = _Shiba_TelnetOpen("127.0.0.1", $port)
Ok(IsArray($pane), "Telnet")
Local $socket = -1, $timer = TimerInit()
While $socket < 0 And TimerDiff($timer) < 5000
    $socket = TCPAccept($listen)
    Sleep(50)
WEnd
TCPSend($socket, "hello over telnet" & @CRLF)
Ok(_Shiba_TerminalShare($pane[0], $pane[1]) And _Shiba_WaitText($pane[0], $pane[1], "hello over telnet", 5000), "its text")
TCPCloseSocket($socket)
TCPCloseSocket($listen)
$pane = _Shiba_SerialOpen("COM250", "9600")
Ok(@error = 3 And IsArray($pane), "a serial port that is not there")
Done("basics")

Func Clean()
    DirRemove($folder, 1)
EndFunc
