#include "Shiba.au3"

; Run only against the temporary vault created by automation_window.
Global $fixture = @ScriptDir & "\..\..\target\debug\examples\automation_window.exe"
If ProcessExists("automation_window.exe") Then Exit 7
Global $result = @TempDir & "\shiba-fixture-" & @AutoItPID & "-" & Random(100000, 999999, 1) & ".txt"
EnvSet("SHIBA_FIXTURE_RESULT", $result)
Global $window = 0
Global $mode = ""
If $CmdLine[0] Then $mode = $CmdLine[1]
If $mode <> "" And Not StringRegExp($mode, "^(terminal|files|dialogs|controls|connect|vnc|services)$") Then Exit 2
Global $pid = Run('"' & $fixture & '" ' & $mode, @ScriptDir)
If Not $pid Then Exit 3
OnAutoItExitRegister("CloseFixture")
Global $timer = TimerInit()
While Not $window And TimerDiff($timer) < 30000
    Local $windows = WinList()
    For $i = 1 To $windows[0][0]
        If WinGetProcess($windows[$i][1]) = $pid And BitAND(WinGetState($windows[$i][1]), 2) And StringInStr($windows[$i][0], "Shibboleet") Then
            $window = $windows[$i][1]
            ExitLoop
        EndIf
    Next
    Sleep(100)
WEnd
If Not $window Then Exit 4
WinActivate($window)
AssertTrue(WinWaitActive($window, "", 5), "active")
WinWaitActive($window, "", 5)
Sleep(450)
AssertTrue(_Shiba_Attach($window), "attached")
If $mode = "dialogs" Then
    CheckDialogs()
    Exit 0
EndIf
If $mode = "vnc" Then
    CheckVnc()
    Exit 0
EndIf
If $mode = "services" Then
    CheckServices()
    Exit 0
EndIf
If $mode = "connect" Then
    CheckConnect()
    Exit 0
EndIf
If $mode = "controls" Then
    CheckControls()
    Exit 0
EndIf
If $mode = "terminal" Then
    CheckTerminal()
    Exit 0
EndIf
If $mode = "files" Then
    CheckFiles()
    WinClose($window)
    If Not ProcessWaitClose($pid, 5) Then Exit 8
    If FileRead($result) <> "OK" Then Exit 9
    ConsoleWrite("PASS files, both contents verified, window closed" & @CRLF)
    Exit 0
EndIf
AssertTrue(_Shiba_WaitElement("login.address"), "login.address")
AssertTrue(_Shiba_Control("header.tools"), "header.tools")
AssertTrue(_Shiba_Control("profiles.search"), "profiles.search")
Local $tabs = _Shiba_List("tabs.")
AssertTrue(IsArray($tabs) And $tabs[0] = 8, "eight editor tabs")
AssertTrue(Not _Shiba_Control("tabs.nonexistent"), "unknown selector rejected")
AssertTrue(_Shiba_TabSelect("terminal"), "terminal click")
AssertTrue(_Shiba_WaitElement("terminal.copy_on_select"), "terminal preferences visible")
If EnvGet("SHIBA_FIXTURE_CAPTURE") <> "" Then
    Sleep(1600)
    FileCopy(EnvGet("SHIBA_FIXTURE_CAPTURE"), EnvGet("SHIBA_FIXTURE_CAPTURE") & ".preferences.ppm", 1)
EndIf
AssertTrue(Not _Shiba_Control("login.address"), "stale field removed")
AssertTrue(_Shiba_Click("terminal.protocol"), "open terminal type")
AssertTrue(_Shiba_WaitElement("terminal.protocol.xterm_256color"), "256-color option")
AssertTrue(_Shiba_Click("terminal.protocol.xterm"), "select xterm")
Sleep(180)
AssertTrue(_Shiba_Click("terminal.dimensions"), "grid settings")
AssertTrue(_Shiba_WaitElement("terminal.dimensions.columns"), "grid width")
AssertTrue(_Shiba_WaitElement("terminal.dimensions.rows"), "grid height")
AssertTrue(_Shiba_Click("terminal.dimensions.close"), "close grid settings")
Sleep(250)
Local $pages[6][2] = [["options", "options.reconnect"], ["ssh", "ssh.cipher"], ["tunnels", "tunnels.remote"], ["files", "files.version"], ["unlock", "unlock.wake"], ["notes", "notes_tab.notes"]]
For $n = 0 To UBound($pages) - 1
    AssertTrue(_Shiba_TabSelect($pages[$n][0]), $pages[$n][0])
    AssertTrue(_Shiba_WaitElement($pages[$n][1]), $pages[$n][1])
Next
AssertTrue(_Shiba_SettingsOpen(), "settings")
AssertTrue(_Shiba_Click("settings.page.appearance"), "appearance")
AssertTrue(_Shiba_WaitElement("settings.ui_size"), "text size")
AssertTrue(_Shiba_Click("settings.cancel"), "close settings")
Sleep(250)
AssertTrue(_Shiba_TabSelect("login"), "login click")
AssertTrue(_Shiba_WaitElement("login.address"), "login restored")
AssertTrue(Not _Shiba_IsAvailable("login.cancel"), "fixture starts with a clean form")
AssertTrue(_Shiba_Click("login.ssh.settings"), "expand SSH")
AssertTrue(_Shiba_WaitElement("login.ssh.port"), "SSH port visible")
AssertTrue(_Shiba_Click("login.ssh.settings"), "collapse SSH")
Sleep(300)
AssertTrue(Not _Shiba_IsAvailable("login.ssh.port"), "SSH port removed")
Local $changed = _Shiba_SetText("login.address", "example.invalid")
AssertTrue($changed, "address input " & @error & "/" & @extended)
$changed = _Shiba_SetText("login.ssh.user", "fixture")
AssertTrue($changed, "user input " & @error & "/" & @extended)
AssertTrue(_Shiba_WaitElement("login.cancel"), "form changed")
Sleep(300)
AssertTrue(_Shiba_Click("login.save"), "save into temporary vault")
AssertTrue(_Shiba_WaitElement("login.ssh.open_files"), "saved profile accepted")
Local $profiles = _Shiba_List("profiles.item.")
AssertTrue(IsArray($profiles) And $profiles[0] = 1, "one profile stored")
If EnvGet("SHIBA_FIXTURE_CAPTURE") <> "" Then Sleep(1600)
WinClose($window)
If Not ProcessWaitClose($pid, 5) Then Exit 8
If FileRead($result) <> "OK" Then
    ConsoleWrite("FAIL fixture data mismatch" & @CRLF)
    Exit 9
EndIf
ConsoleWrite("Fixture closed normally, credentials-free fields verified" & @CRLF)
ConsoleWrite("PASS " & $mode & @CRLF)

Func AssertTrue($ok, $name)
    If Not $ok Then
        ConsoleWrite("FAIL " & $name & @CRLF)
        Local $paths = _Shiba_List()
        If IsArray($paths) Then
            For $j = 1 To $paths[0]
                ConsoleWrite($paths[$j] & @CRLF)
            Next
        EndIf
        Exit 1
    EndIf
    ConsoleWrite("OK " & $name & @CRLF)
EndFunc

; A remote desktop inside the test program: every Delete key makes it lighter.
Func CheckVnc()
    AssertTrue(_Shiba_WaitElement("vnc.screen", 10000), "screen")
    Sleep(500)
    Local $dark = ScreenColor()
    AssertTrue($dark < 100, "the desktop is drawn " & $dark)
    AssertTrue(_Shiba_Click("vnc.ctrl_alt_del"), "send the keys")
    Local $timer = TimerInit()
    While ScreenColor() < $dark + 60 And TimerDiff($timer) < 5000
        Sleep(100)
    WEnd
    AssertTrue(ScreenColor() >= $dark + 60, "the server got them " & ScreenColor())
    AssertTrue(_Shiba_Click("vnc.native"), "real size")
    Sleep(300)
    Local $size = ControlGetPos($window, "", _Shiba_Control("vnc.screen"))
    AssertTrue($size[2] <= 330, "desktop is small " & $size[2])
    AssertTrue(_Shiba_SetChecked("vnc.fit", True), "fit")
    Sleep(300)
    $size = ControlGetPos($window, "", _Shiba_Control("vnc.screen"))
    AssertTrue($size[2] > 400, "desktop fills the page " & $size[2])
    Local $tabs = _Shiba_TabList()
    AssertTrue(_Shiba_Click("session." & $tabs[1][0] & ".close"), "close the desktop")
    AssertTrue(_Shiba_WaitGone("vnc.screen"), "closed")
    ConsoleWrite("PASS vnc" & @CRLF)
EndFunc

Func ScreenColor()
    Local $place = WinGetPos(_Shiba_Control("vnc.screen"))
    If @error Then Return -1
    Return BitAND(PixelGetColor($place[0] + $place[2] / 2, $place[1] + $place[3] / 2), 0xFF)
EndFunc

Func CheckServices()
    AssertTrue(_Shiba_SetText("login.address", "example.invalid"), "address")
    AssertTrue(_Shiba_SetText("login.ssh.user", "fixture"), "user")
    Local $kinds[6] = ["winrm", "rdp", "vnc", "ftps", "webdav", "telnet"]
    For $kind In $kinds
        AssertTrue(_Shiba_ScrollTo("editor.body", "login.add." & $kind), "scroll to " & $kind)
        AssertTrue(_Shiba_Click("login.add." & $kind), "add " & $kind)
        Sleep(400)
    Next
    AssertTrue(_Shiba_Click("login.save"), "save")
    Sleep(600)
    For $kind In $kinds
        AssertTrue(_Shiba_ScrollTo("editor.body", "login.address", 3), "to the top")
        AssertTrue(_Shiba_ScrollTo("editor.body", "login." & $kind & ".open"), "scroll to open " & $kind)
        AssertTrue(_Shiba_Click("login." & $kind & ".open"), "open " & $kind)
        Sleep(1500)
        ; The address leads nowhere: the window opens and tells so, or the log does (VNC).
        Local $sign = ""
        If $kind = "winrm" Then $sign = "\.winrm\.password$"
        If $kind = "telnet" Then $sign = "\.surface$"
        If $kind = "ftps" Or $kind = "webdav" Then $sign = "\.list$"
        If $kind = "rdp" Then $sign = "^session\.\d+\.tab$"
        If $kind = "vnc" Then $sign = "^log\.list$"
        Local $names, $seen = False, $since = TimerInit()
        Do
            $names = _Shiba_List()
            If IsArray($names) Then
                For $i = 1 To $names[0]
                    If StringRegExp($names[$i], $sign) Then $seen = True
                Next
            EndIf
            If Not $seen Then Sleep(150)
        Until $seen Or TimerDiff($since) > 8000
        AssertTrue($seen, "window of " & $kind)
        ; With many tabs the first one is out of sight.
        If _Shiba_IsAvailable("workspace.tabs_bar") Then
            AssertTrue(_Shiba_ScrollTo("workspace.tabs_bar", "workspace.editor", 3, 60, True), "first tab " & @error)
            AssertTrue(_Shiba_Click("workspace.editor"), "back")
        EndIf
        Sleep(400)
    Next
    ConsoleWrite("PASS services" & @CRLF)
EndFunc

; A real SSH login to a server inside the test program, a command and its answer.
Func CheckConnect()
    AssertTrue(_Shiba_WaitElement("login.address"), "login page")
    Local $pane = _Shiba_Connect("local server")
    AssertTrue(@error = 15 And @extended = 1, "an unknown server key is a question " & @error & "/" & @extended)
    AssertTrue(_Shiba_Click("host_key.save"), "accept the key of the test server")
    AssertTrue(_Shiba_WaitGone("host_key.save"), "question closed")
    If _Shiba_WaitElement("banner.ok", 5000) Then _Shiba_Click("banner.ok")
    Local $timer = TimerInit(), $list
    Do
        Sleep(150)
        $list = _Shiba_TerminalList()
    Until (IsArray($list) And $list[0][0] = 1) Or TimerDiff($timer) > 15000
    AssertTrue(IsArray($list) And $list[0][0] = 1, "terminal opened")
    CheckShell($list[1][0], $list[1][1], 42)
    ; The key is known now: the second time nothing is asked.
    AssertTrue(_Shiba_Click("tabs.login") Or _Shiba_Click("workspace.editor"), "back to the profiles")
    $pane = _Shiba_Connect("local server")
    AssertTrue(IsArray($pane), "connect by name " & @error & "/" & @extended)
    AssertTrue($pane[1] <> $list[1][1], "a new pane")
    CheckShell($pane[0], $pane[1], 43)
    ConsoleWrite("PASS connect" & @CRLF)
EndFunc

Func CheckShell($session, $pane, $n)
    Local $base = "session." & $session & ".terminal." & $pane & "."
    AssertTrue(_Shiba_WaitElement($base & "menu"), "menu of the pane")
    AssertTrue(_Shiba_Click($base & "menu"), "open the menu")
    AssertTrue(_Shiba_WaitElement($base & "menu.read_screen"), "permission")
    AssertTrue(_Shiba_Click($base & "menu.read_screen"), "allow reading")
    _Shiba_WaitGone($base & "menu.read_screen")
    ; The sum shows that the shell ran it: the typed line does not hold the answer.
    AssertTrue(_Shiba_TerminalType($session, $pane, "echo shiba-$((" & $n - 2 & "+2))", True), "type a command " & @error & "/" & @extended)
    _Shiba_WaitText($session, $pane, "shiba-" & $n, 10000)
    AssertTrue(@error = 0, "answer of the shell " & @error & "/" & @extended)
EndFunc

; Every helper of the library that is not covered by the other scenarios.
Func CheckControls()
    AssertTrue(_Shiba_WaitElement("login.address"), "login page")
    Local $windows = _Shiba_Windows($pid)
    AssertTrue($windows[0] = 1 And $windows[1] = $window, "one window with controls")
    AssertTrue(_Shiba_SetText("login.address", "example.invalid"), "address")
    AssertTrue(_Shiba_SetText("login.ssh.user", "fixture"), "user")
    AssertTrue(_Shiba_GetValue("login.address") == "example.invalid", "read a field back")
    AssertTrue(_Shiba_WaitElement("login.save"), "can be saved")
    AssertTrue(_Shiba_Click("login.save"), "save")
    AssertTrue(_Shiba_WaitElement("login.ssh.open_files"), "saved")
    Local $list = _Shiba_ProfileList()
    AssertTrue(IsArray($list) And $list[0][0] = 1, "one profile")
    Local $name = $list[1][1]
    AssertTrue($name <> "" And _Shiba_Find("profiles.item.", $name) == $list[1][0], "find a profile by its name")
    AssertTrue(_Shiba_Find("profiles.item.", "nobody") = "" And @error = 3, "unknown profile")
    AssertTrue(_Shiba_ProfileSelect($name), "choose a profile " & @error & "/" & @extended)
    ; Secrets have names but no text for a script.
    AssertTrue(Not _Shiba_SetText("login.ssh.password", "x") And @error = 6, "password refused")
    Local $info = _Shiba_Element("login.ssh.password")
    AssertTrue(Not @error And $info[2] = "password" And $info[5] = "", "password not readable")
    ; The context menu of a row, and out of it with a key.
    AssertTrue(_Shiba_RightClick($list[1][0]), "right click")
    AssertTrue(_Shiba_WaitElement("profiles.context.connect"), "context menu " & @error)
    AssertTrue(_Shiba_Key("{ESC}"), "escape")
    AssertTrue(_Shiba_WaitGone("profiles.context.connect"), "menu closed")
    ; Boxes, numbers and lists.
    AssertTrue(_Shiba_TabSelect("terminal"), "terminal page")
    AssertTrue(_Shiba_WaitElement("terminal.x11_forwarding"), "X11 box")
    AssertTrue(_Shiba_IsChecked("tabs.terminal"), "chosen tab is marked")
    AssertTrue(_Shiba_SetChecked("terminal.x11_forwarding", True), "tick " & @error)
    AssertTrue(_Shiba_IsChecked("terminal.x11_forwarding") And _Shiba_IsEnabled("terminal.x11_display"), "field follows")
    AssertTrue(_Shiba_SetChecked("terminal.x11_forwarding", False), "untick")
    AssertTrue(Not _Shiba_IsEnabled("terminal.x11_display") And @error = 0, "a disabled field is described")
    AssertTrue(Not _Shiba_IsAvailable("terminal.x11_display"), "and cannot be clicked")
    AssertTrue(_Shiba_SetNumber("terminal.opacity", 80), "slider " & @error & "/" & @extended)
    AssertTrue(_Shiba_GetValue("terminal.opacity") = 80, "slider moved")
    AssertTrue(_Shiba_Drag("terminal.opacity", -30, 0), "drag the slider")
    Sleep(200)
    AssertTrue(_Shiba_GetValue("terminal.opacity") < 60, "dragged to " & _Shiba_GetValue("terminal.opacity"))
    AssertTrue(_Shiba_Select("terminal.protocol", "terminal.protocol.xterm"), "choose from a list")
    AssertTrue(_Shiba_WaitGone("terminal.protocol.xterm"), "list closed")
    AssertTrue(_Shiba_Click("terminal.dimensions"), "grid")
    AssertTrue(_Shiba_WaitElement("dialog.title"), "title of the dialog")
    Sleep(200)
    Local $before = ControlGetPos($window, "", _Shiba_Control("dialog.title"))
    AssertTrue(_Shiba_Drag("dialog.title", 60, 40), "drag the dialog")
    Sleep(300)
    Local $after = ControlGetPos($window, "", _Shiba_Control("dialog.title"))
    AssertTrue(Abs($after[0] - $before[0] - 60) < 6 And Abs($after[1] - $before[1] - 40) < 6, "dialog moved by " & $after[0] - $before[0] & "," & $after[1] - $before[1])
    AssertTrue(_Shiba_Click("dialog.close"), "close the dialog")
    AssertTrue(_Shiba_WaitGone("dialog.close"), "dialog closed")
    ; The width of the list on the left.
    $before = ControlGetPos($window, "", _Shiba_Control("profiles.resize"))
    AssertTrue(_Shiba_Drag("profiles.resize", 40, 0), "drag a divider " & @error)
    Sleep(300)
    $after = ControlGetPos($window, "", _Shiba_Control("profiles.resize"))
    AssertTrue($after[0] > $before[0] + 20, "divider moved")
    AssertTrue(_Shiba_SettingsOpen(), "settings")
    AssertTrue(_Shiba_Click("settings.page.assistant"), "assistant page")
    AssertTrue(_Shiba_WaitElement("assistants_ui.add_assistant"), "assistant page mounted")
    AssertTrue(_Shiba_ScrollTo("settings.body", "settings_dialogs.fields.show_agent_panel"), "scroll to a setting")
    AssertTrue(_Shiba_Click("settings.cancel"), "close settings")
    AssertTrue(_Shiba_WaitGone("settings.cancel"), "settings closed")
    ; What is on screen has names, and each name only once.
    Local $all = _Shiba_Elements(), $seen = "|"
    AssertTrue(IsArray($all) And $all[0][0] > 40, "described " & $all[0][0] & " controls")
    For $i = 1 To $all[0][0]
        AssertQuiet(Not StringInStr($seen, "|" & $all[$i][0] & "|", 1), "twice: " & $all[$i][0])
        $seen &= $all[$i][0] & "|"
    Next
    ConsoleWrite("PASS controls" & @CRLF)
EndFunc

Func AssertQuiet($ok, $name)
    If Not $ok Then AssertTrue(False, $name)
EndFunc

Func CheckDialogs()
    AssertTrue(_Shiba_SettingsOpen(), "settings")
    Local $pages[10][2] = [["general", "settings.closing"], ["appearance", "settings.ui_size"], ["profiles", "settings.profiles.flat"], ["terminal", "settings_dialogs.fields.font_size"], ["notifications", "settings_dialogs.fields.on_information"], ["proxy", "proxy_ui.fields.use_proxy"], ["assistant", "settings_dialogs.fields.show_agent_panel"], ["snippets", "settings_dialogs.fields.add_snippet"], ["scanner", "netscan_tab.options_page.max_in_flight"], ["updates", "settings_dialogs.fields.update_feed_url"]]
    For $n = 0 To UBound($pages) - 1
        AssertTrue(_Shiba_Click("settings.page." & $pages[$n][0]), $pages[$n][0])
        If $pages[$n][0] = "assistant" Then
            AssertTrue(_Shiba_WaitElement("assistants_ui.add_assistant"), "assistant page mounted")
            For $step = 1 To 20
                If _Shiba_IsAvailable($pages[$n][1]) Then ExitLoop
                AssertTrue(_Shiba_Scroll("settings.body", -3), "scroll down")
                Sleep(270)
            Next
        EndIf
        AssertTrue(_Shiba_WaitElement($pages[$n][1], 2000), $pages[$n][1])
        If $pages[$n][0] = "assistant" Then Sleep(600)
    Next
    AssertTrue(_Shiba_Click("settings.cancel"), "dismiss preferences")
    Local $dialogs[6][3] = [["tools", "serial_connection", "dialog.serial_dialog_ui.cancel"], ["tools", "telnet_connection", "dialog.telnet_dialog_ui.cancel"], ["tools", "open_remote_filesystem", "remote_dialog.cancel"], ["profile", "load_profile", "file_pick.cancel"], ["profile", "save_profile_as", "file_pick.cancel"], ["tools", "clipboard_history", "dialog.close"]]
    For $n = 0 To UBound($dialogs) - 1
        Sleep(230)
        AssertTrue(_Shiba_Click("header." & $dialogs[$n][0]), "open menu")
        AssertTrue(_Shiba_WaitElement("menu." & $dialogs[$n][1]), "menu ready")
        AssertTrue(_Shiba_Click("menu." & $dialogs[$n][1]), $dialogs[$n][1])
        AssertTrue(_Shiba_WaitElement($dialogs[$n][2], 2000), "dialog open")
        Sleep(180)
        AssertTrue(_Shiba_Click($dialogs[$n][2]), "dismiss dialog")
        Sleep(200)
        AssertTrue(Not _Shiba_IsAvailable($dialogs[$n][2]), "dialog closed")
    Next
    ConsoleWrite("PASS dialogs" & @CRLF)
EndFunc

Func CheckFiles()
    Local $rows, $session, $left = "", $right = "", $started = TimerInit()
    Do
        $rows = _Shiba_FileList()
        If Not IsArray($rows) Then ExitLoop
        For $i = 1 To $rows[0][0]
            $session = $rows[$i][0]
            If $rows[$i][3] == "upload.txt" Then $left = $rows[$i][1]
            If $rows[$i][3] == "download.txt" Then $right = $rows[$i][1]
        Next
        If $left <> "" And $right <> "" Then ExitLoop
        Sleep(120)
    Until TimerDiff($started) > 5000
    AssertTrue($left <> "" And $right <> "" And $left <> $right, "read two file panes")
    Local $base = "session." & $session & ".files.", $local = $base & $left & ".", $remote = $base & $right & "."
    AssertTrue(_Shiba_Click($local & "sort.size"), "sort by size")
    AssertTrue(_Shiba_Click($remote & "sort.name"), "sort by name")
    AssertTrue(_Shiba_SetText($local & "filter", "upload"), "local filter " & @error & "/" & @extended)
    Sleep(200)
    AssertTrue(Not _Shiba_FileFind($session, $left, "notes.txt"), "filtered row not actionable")
    AssertTrue(_Shiba_SetText($local & "filter", ""), "reset filter")
    AssertTrue(_Shiba_Click($remote & "if_exists"), "conflict policy")
    AssertTrue(_Shiba_WaitElement($remote & "if_exists.ask"), "ask available")
    AssertTrue(_Shiba_Click($remote & "if_exists.ask"), "keep ask")
    Sleep(220)
    CopyFixtureFile($session, $left, $right, "upload.txt")
    CopyFixtureFile($session, $right, $left, "download.txt")
    AssertTrue(_Shiba_WaitTransfers(10000) = "" And @error = 0, "transfers are done " & @error)
    Local $transfers = _Shiba_TransferList()
    AssertTrue(IsArray($transfers) And $transfers[0][0] = 2 And $transfers[1][2] = "done", "two transfers in the list")
    ; The same with the mouse: a file is dropped on the other panel.
    AssertTrue(_Shiba_DragTo($local & "item." & _Shiba_FileFind($session, $left, "notes.txt"), $remote & "list"), "drag a file " & @error & "/" & @extended)
    WaitForFile($session, $right, "notes.txt")
    Local $tabs = _Shiba_TabList()
    AssertTrue(IsArray($tabs) And $tabs[0][0] = 1 And $tabs[1][1] <> "", "one tab with a title")
    ; The line behind a column.
    Local $line = $remote & "column.size", $wide = ControlGetPos($window, "", _Shiba_Control($line))
    AssertTrue(IsArray($wide), "line of a column " & $line)
    AssertTrue(_Shiba_Drag($line, 30, 0), "drag the line " & @error & "/" & @extended)
    Sleep(300)
    Local $narrow = ControlGetPos($window, "", _Shiba_Control($line))
    AssertTrue($narrow[0] > $wide[0] + 20, "column is wider " & $wide[0] & ">" & $narrow[0])
    AssertTrue(_Shiba_Click($remote & "toolbar.compare"), "compare")
    Sleep(200)
    AssertTrue(_Shiba_Click($remote & "toolbar.compare"), "stop comparing")
    FileMenu($remote, "local", "new_file")
    AssertTrue(_Shiba_WaitElement($remote & "dialog.name"), "create dialog")
    AssertTrue(_Shiba_SetText($remote & "dialog.name", "fixture.txt"), "file name")
    AssertTrue(_Shiba_Click($remote & "dialogs.confirm.action"), "create temporary file")
    WaitForFile($session, $left, "fixture.txt")
    AssertTrue(_Shiba_FileSelect($session, $left, _Shiba_FileFind($session, $left, "fixture.txt")), "select created file")
    FileMenu($remote, "local", "rename")
    AssertTrue(_Shiba_WaitElement($remote & "dialog.rename"), "rename dialog")
    AssertTrue(_Shiba_SetText($remote & "dialog.rename", "renamed.txt"), "new name")
    AssertTrue(_Shiba_Click($remote & "dialogs.confirm.action"), "rename temporary file")
    WaitForFile($session, $left, "renamed.txt")
    AssertTrue(_Shiba_FileSelect($session, $left, _Shiba_FileFind($session, $left, "renamed.txt")), "select renamed file")
    FileMenu($remote, "local", "delete")
    AssertTrue(_Shiba_WaitElement($remote & "dialogs.confirm.cancel"), "delete dialog")
    AssertTrue(_Shiba_Click($remote & "dialogs.confirm.cancel"), "cancel deletion")
    WaitForFile($session, $left, "renamed.txt")
    If EnvGet("SHIBA_FIXTURE_CAPTURE") <> "" Then Sleep(1400)
EndFunc

Func FileMenu($scope, $side, $action)
    Local $menu = $scope & "menu." & $side
    Sleep(180)
    AssertTrue(_Shiba_Click($menu), "open " & $side)
    AssertTrue(_Shiba_WaitElement($menu & "." & $action), "available " & $action)
    AssertTrue(_Shiba_Click($menu & "." & $action), "choose " & $action)
    Sleep(220)
EndFunc

Func WaitForFile($session, $pane, $name)
    Local $started = TimerInit(), $key
    Do
        Sleep(150)
        $key = _Shiba_FileFind($session, $pane, $name)
    Until $key <> "" Or TimerDiff($started) > 4000
    AssertTrue($key <> "", "found " & $name)
EndFunc

Func CopyFixtureFile($session, $source, $target, $name)
    Local $key = _Shiba_FileFind($session, $source, $name)
    AssertTrue($key <> "", "resolve " & $name)
    AssertTrue(_Shiba_FileSelect($session, $source, $key), "select " & $name)
    Local $transfer = "session." & $session & ".files." & $source & ".transfer"
    AssertTrue(_Shiba_WaitElement($transfer), "selection accepted")
    AssertTrue(_Shiba_Click($transfer), "transfer " & $name)
    Local $started = TimerInit()
    Do
        Sleep(200)
        $key = _Shiba_FileFind($session, $target, $name)
    Until $key <> "" Or TimerDiff($started) > 7000
    AssertTrue($key <> "", "destination contains " & $name)
EndFunc

Func CheckTerminal()
    Local $items = _Shiba_TerminalList()
    AssertTrue(IsArray($items) And $items[0][0] = 1, "terminal pane")
    Local $session = $items[1][0], $pane = $items[1][1]
    Local $base = "session." & $session & ".terminal." & $pane & "."
    Local $screen = _Shiba_TerminalRead($session, $pane)
    AssertTrue(@error = 8 And $screen = "", "private by default " & @error & "/" & @extended)
    AssertTrue(_Shiba_Click($base & "menu"), "terminal menu")
    AssertTrue(_Shiba_WaitElement($base & "menu.read_screen"), "permission")
    AssertTrue(_Shiba_Click($base & "menu.read_screen"), "share fixture")
    Sleep(250)
    $screen = _Shiba_TerminalRead($session, $pane)
    AssertTrue(StringInStr($screen, "Shiba online"), "screen " & @error & "/" & @extended)
    Local $status, $reply = _Shiba_LastOutput($session, $pane, $status)
    AssertTrue($reply == "Shiba online" And $status = 0 And @extended = 1, "first answer")
    $screen = _Shiba_WaitText($session, $pane, "admin@shiba")
    AssertTrue(Not @error And StringInStr($screen, "Shiba online"), "prompt visible")
    _Shiba_WaitText($session, $pane, "absent", 150)
    AssertTrue(@error = 4, "missing text times out")
    $reply = _Shiba_WaitOutput($session, $pane, 1, $status, 8000)
    AssertTrue($status = 7 And $reply == ChrW(1054) & ChrW(1096) & ChrW(1080) & ChrW(1073) & ChrW(1082) & ChrW(1072) & " 7", "Unicode and exit code " & @error & "/" & @extended)
    $reply = _Shiba_WaitOutput($session, $pane, 2, $status, 8000)
    AssertTrue($reply == "Shiba online" And $status = 0 And @extended = 3, "repeated answer")
    _Shiba_WaitOutput($session, $pane, 1, $status, 500)
    AssertTrue(@error = 13, "skipped result detected")
    AssertTrue(_Shiba_TerminalType($session, $pane, "status", True), "type into the pane " & @error & "/" & @extended)
    AssertTrue(_Shiba_IsAvailable($base & "scroll") And _Shiba_IsAvailable($base & "title"), "scroll bar and title")
    AssertTrue(_Shiba_Click($base & "menu"), "reopen menu")
    AssertTrue(_Shiba_WaitElement($base & "menu.read_screen"), "permission visible")
    AssertTrue(_Shiba_Click($base & "menu.read_screen"), "revoke permission")
    Sleep(200)
    $screen = _Shiba_TerminalRead($session, $pane)
    AssertTrue(@error = 8 And $screen = "", "output revoked")
    AssertTrue(_Shiba_Click($base & "find"), "open search")
    AssertTrue(_Shiba_WaitElement($base & "find.query"), "search field")
    AssertTrue(_Shiba_SetText($base & "find.query", "online"), "search text")
    AssertTrue(_Shiba_WaitElement($base & "find.next"), "matches present")
    AssertTrue(_Shiba_Click($base & "find.next"), "older match")
    AssertTrue(_Shiba_Click($base & "find.previous"), "newer match")
    AssertTrue(_Shiba_Click($base & "find.close"), "close search")
    ConsoleWrite("PASS terminal" & @CRLF)
EndFunc

Func CloseFixture()
    If FileExists($result) Then FileDelete($result)
    If Not ProcessExists($pid) Then Return
    If $window And WinGetProcess($window) = $pid Then WinClose($window)
    If ProcessWaitClose($pid, 4) Then
        ConsoleWrite("Fixture closed normally" & @CRLF)
        Return
    EndIf
    ; A dirty profile may keep the app alive after WM_CLOSE. Only terminate
    ; the fixture started by this run, never the interactive Shibboleet app.
    Local $items = ProcessList("automation_window.exe")
    For $j = 1 To $items[0][0]
        If $items[$j][1] = $pid Then ProcessClose($pid)
    Next
    If Not ProcessWaitClose($pid, 5) Then ConsoleWrite("FAIL fixture cleanup" & @CRLF)
EndFunc
