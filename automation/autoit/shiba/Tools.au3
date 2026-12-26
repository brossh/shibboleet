#include-once
; The windows of the Tools menu: many servers, search in all terminals, palette, clipboard,
; journal, scanner, bundles of profiles, other connections.
#include "Login.au3"

; Opens a window of the Tools or the Profile menu unless $sSign shows that it is open.
Func __ShibaTool($sTool, $sSign)
    If _Shiba_IsAvailable($sSign) Then Return True
    If Not _Shiba_ToolOpen($sTool) Or Not _Shiba_WaitDescribed($sSign) Then Return SetError(@error, 0, False)
    Sleep(150)
    Return True
EndFunc

; Runs one command on several connected servers, given by the names of their profiles in an
; array, and waits for all answers: [0][0] = count, [n][0] = servers with the same answer,
; [n][1] = done or failed, [n][2] = text (at most 200 lines).
; @error 15: the program asks about a dangerous command, a person decides.
Func _Shiba_RunMany(Const ByRef $aServers, $sCommand, $iSeconds = 60)
    If UBound($aServers, 0) <> 1 Or UBound($aServers) = 0 Or $sCommand = "" Then Return SetError(2, 0, 0)
    If Not __ShibaTool("run_many", "app.run_many.run_many_window.command") Then Return SetError(@error, 0, 0)
    If _Shiba_IsAvailable("run_many.clear") And Not _Shiba_Press("run_many.clear") Then Return SetError(@error, 0, 0)
    Local $path
    For $i = 0 To UBound($aServers) - 1
        $path = _Shiba_Find("run_many.target.", $aServers[$i])
        If @error Then Return SetError(@error, $i, 0)
        If Not _Shiba_Fill($path, True) Then Return SetError(@error, $i, 0)
    Next
    If Not _Shiba_Fill("app.run_many.run_many_window.command", $sCommand) Then Return SetError(@error, 0, 0)
    If Not _Shiba_Fill("app.run_many.run_many_window.seconds", $iSeconds) Then Return SetError(@error, 0, 0)
    ; It stays off while none of the servers is connected.
    If Not _Shiba_WaitElement("run_many.submit", 2000) Then Return SetError(16, 0, 0)
    If Not _Shiba_Press("run_many.submit") Then Return SetError(@error, 0, 0)
    Sleep(250)
    If _Shiba_Question() = "run_many" Then Return SetError(15, 0, 0)
    Local $answers = _Shiba_RunManyWait($iSeconds * 1000 + 5000)
    Return SetError(@error, @extended, $answers)
EndFunc

; The answers when every server has given one; also after a person has allowed the command.
Func _Shiba_RunManyWait($iTimeout = 65000)
    Local $timer = TimerInit(), $rows, $match, $list, $busy
    Do
        Sleep(150)
        $rows = _Shiba_Elements("run_many.answer.")
        If @error Then ContinueLoop
        Local $list[1][3] = [[0, "", ""]]
        $busy = _Shiba_IsAvailable("app.run_many.run_many_window.stop")
        For $i = 1 To $rows[0][0]
            $match = StringRegExp($rows[$i][0], "^run_many\.answer\.([0-9a-f]+)\.servers\.(\w+)$", 1)
            If Not IsArray($match) Then ContinueLoop
            If $match[1] = "running" Then $busy = True
            $list[0][0] += 1
            ReDim $list[$list[0][0] + 1][3]
            $list[$list[0][0]][0] = $rows[$i][1]
            $list[$list[0][0]][1] = $match[1]
            For $j = 1 To $rows[0][0]
                If $rows[$j][0] = "run_many.answer." & $match[0] & ".text" Then $list[$list[0][0]][2] = $rows[$j][1]
            Next
        Next
        If Not $busy And $list[0][0] Then Return $list
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, 0)
EndFunc

; Looks for a text in all open terminals: [0][0] = count, [n][0] = path to click, [n][1] = line.
; Several panes in one window or several tabs, it does not matter.
Func _Shiba_FindEverywhere($sText, $bMatchCase = False)
    If $sText = "" Then Return SetError(2, 0, 0)
    If Not _Shiba_IsAvailable("find_all.query") Then
        Local $panes = _Shiba_TerminalList()
        If @error Then Return SetError(@error, 0, 0)
        If Not $panes[0][0] Then Return SetError(3, 0, 0)
        If Not _Shiba_TerminalContext($panes[1][0], $panes[1][1], "findeverywhere") Or Not _Shiba_WaitElement("find_all.query") Then Return SetError(@error, 0, 0)
        Sleep(150)
    EndIf
    If Not _Shiba_Fill("app.find_all.find_all_window.case_sensitive", $bMatchCase) Or Not _Shiba_Fill("find_all.query", $sText) Then Return SetError(@error, 0, 0)
    If Not _Shiba_Press("app.find_all.find_all_window.find") Then Return SetError(@error, 0, 0)
    Sleep(300)
    Local $rows = _Shiba_Elements("find_all.match.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[$rows[0][0] + 1][2]
    $list[0][0] = $rows[0][0]
    For $i = 1 To $rows[0][0]
        $list[$i][0] = $rows[$i][0]
        $list[$i][1] = $rows[$i][1]
    Next
    Return $list
EndFunc

Func _Shiba_FindEverywhereClose()
    If Not _Shiba_Press("app.find_all.find_all_window.close") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone("find_all.query")
    Return SetError(@error, 0, $ok)
EndFunc

; What was copied lately, the newest first as shown: [0][0] = count, [n][0] = number for
; clipboard.entry.N.copy and .forget. The texts themselves may be secrets: they are not given.
Func _Shiba_ClipboardList()
    If Not __ShibaTool("clipboard_history", "clipboard_history.history_window.paused") Then Return SetError(@error, 0, 0)
    Local $rows = _Shiba_Elements("clipboard.entry."), $list[1][1] = [[0]], $match
    If @error Then Return SetError(@error, @extended, 0)
    For $i = 1 To $rows[0][0]
        $match = StringRegExp($rows[$i][0], "^clipboard\.entry\.(\d+)\.copy$", 1)
        If Not IsArray($match) Then ContinueLoop
        $list[0][0] += 1
        ReDim $list[$list[0][0] + 1][1]
        $list[$list[0][0]][0] = $match[0]
    Next
    Return $list
EndFunc

; Stops or goes on remembering what is copied, for example before a script copies much.
Func _Shiba_ClipboardPause($bOn = True)
    If Not __ShibaTool("clipboard_history", "clipboard_history.history_window.paused") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill("clipboard_history.history_window.paused", $bOn), $err = @error
    _Shiba_DialogClose()
    Return SetError($err, 0, $ok)
EndFunc

; The work journal: lines of a period (today, week, month, all), only problems if wanted.
; [0][0] = count, [n][0] = path, [n][1] = what was done and how it ended.
Func _Shiba_JournalList($sPeriod = "today", $bProblems = False, $sWords = "")
    If Not StringRegExp($sPeriod, "^(today|week|month|all)$") Then Return SetError(2, 0, 0)
    If Not __ShibaTool("journal", "journal.period.today") Then Return SetError(@error, 0, 0)
    If Not _Shiba_Fill("journal.period." & $sPeriod, True) Or Not _Shiba_Fill("app.journal.journal_contents.problems", $bProblems) Or Not _Shiba_Fill("app.journal.journal_contents.words", $sWords) Then Return SetError(@error, 0, 0)
    Sleep(300)
    Local $rows = _Shiba_Elements("journal.item.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[$rows[0][0] + 1][2]
    $list[0][0] = $rows[0][0]
    For $i = 1 To $rows[0][0]
        $list[$i][0] = $rows[$i][0]
        $list[$i][1] = $rows[$i][1]
    Next
    Return $list
EndFunc

; Adds a note of your own. @error 16: the journal is switched off.
Func _Shiba_JournalNote($sText)
    If $sText = "" Then Return SetError(2, 0, False)
    If Not __ShibaTool("journal", "journal.period.today") Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("app.journal.journal_contents.note", $sText) Or Not _Shiba_Press("app.journal.journal_contents.add_note", 1500) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitValue("app.journal.journal_contents.note", "")
    Return SetError(@error, 0, $ok)
EndFunc

; Opens the scanner in a tab and looks for hosts between two addresses.
Func _Shiba_ScanStart($sFrom, $sTo, $sPreset = "quick")
    If Not StringRegExp($sPreset, "^(quick|ports|shares)$") Then Return SetError(2, 0, False)
    If Not __ShibaTool("network_scanner", "netscan_tab.address") Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("netscan_tab.address", $sFrom) Or Not _Shiba_Fill("netscan_tab.address_to", $sTo) Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("scanner.preset." & $sPreset, True) Or Not _Shiba_Press("netscan_tab.start") Then Return SetError(@error, 0, False)
    Return True
EndFunc

; Waits for the end and returns the hosts on screen: [0][0] = count, [n][0] = path of the row
; without the column, [n][1] = address, [n][2] = name, [n][3] = MAC, [n][4] = open ports.
Func _Shiba_ScanWait($iTimeout = 120000)
    Local $timer = TimerInit()
    Sleep(300)
    While _Shiba_IsAvailable("scanner.stop") Or Not _Shiba_IsAvailable("netscan_tab.start")
        If @error And @error <> 3 Then Return SetError(@error, 0, 0)
        If TimerDiff($timer) >= $iTimeout Then Return SetError(4, 0, 0)
        Sleep(200)
    WEnd
    Local $rows = _Shiba_Elements("scanner.host."), $list[1][5] = [[0]], $match, $at
    If @error Then Return SetError(@error, @extended, 0)
    For $i = 1 To $rows[0][0]
        $match = StringRegExp($rows[$i][0], "^(scanner\.host\.[0-9a-f]+)\.(address|name|mac|ports)$", 1)
        If Not IsArray($match) Then ContinueLoop
        $at = 0
        For $j = 1 To $list[0][0]
            If $list[$j][0] = $match[0] Then $at = $j
        Next
        If Not $at Then
            $list[0][0] += 1
            $at = $list[0][0]
            ReDim $list[$at + 1][5]
            $list[$at][0] = $match[0]
        EndIf
        Switch $match[1]
            Case "address"
                $list[$at][1] = $rows[$i][1]
            Case "name"
                $list[$at][2] = $rows[$i][1]
            Case "mac"
                $list[$at][3] = $rows[$i][1]
            Case "ports"
                $list[$at][4] = $rows[$i][1]
        EndSwitch
    Next
    Return $list
EndFunc

; All profiles into one new file. Passwords do not go into it.
Func _Shiba_BundleExport($sFile, $iTimeout = 10000)
    If $sFile = "" Or FileExists($sFile) Then Return SetError(2, 0, False)
    If Not __ShibaTool("profile_bundles", "file_pick.export.path") Then Return SetError(@error, 0, False)
    Local $err = 0, $timer
    If Not _Shiba_Fill("file_pick.export.path", $sFile) Or Not _Shiba_Press("file_pick.export.submit") Then $err = @error
    $timer = TimerInit()
    While Not $err And Not FileExists($sFile)
        If TimerDiff($timer) >= $iTimeout Then $err = 4
        Sleep(50)
    WEnd
    If _Shiba_IsAvailable("dialog.profile_dialog.close") Then _Shiba_Press("dialog.profile_dialog.close")
    _Shiba_WaitGone("file_pick.export.path", 2000)
    Return SetError($err, 0, $err = 0)
EndFunc

; A terminal opens even when nothing answers, with a button to try again. Then @error is 3
; and the pane is returned all the same, to read or to close it.
Func __ShibaLinkWait(Const ByRef $aBefore, $iTimeout)
    Local $pane = _Shiba_WaitTerminal($aBefore, $iTimeout), $timer = TimerInit()
    If @error Then Return SetError(@error, @extended, 0)
    Do
        If _Shiba_IsAvailable("session." & $pane[0] & ".terminal." & $pane[1] & ".reconnect") Then Return SetError(3, 0, $pane)
        Sleep(50)
    Until TimerDiff($timer) >= 1000
    Return $pane
EndFunc

; A Telnet terminal without a profile. Returns [session, pane].
Func _Shiba_TelnetOpen($sHost, $iPort = 23, $iTimeout = 20000)
    Local $before = _Shiba_TerminalList()
    If @error Then Return SetError(@error, 0, 0)
    If Not __ShibaTool("telnet_connection", "dialog.telnet_dialog_ui.host") Then Return SetError(@error, 0, 0)
    If Not _Shiba_Fill("dialog.telnet_dialog_ui.host", $sHost) Or Not _Shiba_Fill("dialog.telnet_dialog_ui.port", $iPort) Or Not _Shiba_Press("dialog.telnet_dialog_ui.connect") Then
        Local $err = @error
        _Shiba_Press("dialog.telnet_dialog_ui.cancel", 500)
        Return SetError($err, 0, 0)
    EndIf
    Local $pane = __ShibaLinkWait($before, $iTimeout)
    Return SetError(@error, @extended, $pane)
EndFunc

; A serial port: _Shiba_SerialOpen("COM3", "115200,8,N,1,none"). Returns [session, pane].
Func _Shiba_SerialOpen($sPort, $sSettings = "9600", $iTimeout = 10000)
    Local $before = _Shiba_TerminalList()
    If @error Then Return SetError(@error, 0, 0)
    If Not __ShibaTool("serial_connection", "dialog.serial_dialog_ui.path") Then Return SetError(@error, 0, 0)
    If Not _Shiba_Fill("dialog.serial_dialog_ui.path", $sPort) Or Not _Shiba_Fill("dialog.serial_dialog_ui.config", $sSettings) Or Not _Shiba_Press("dialog.serial_dialog_ui.connect") Then
        Local $err = @error
        _Shiba_Press("dialog.serial_dialog_ui.cancel", 500)
        Return SetError($err, 0, 0)
    EndIf
    Local $pane = __ShibaLinkWait($before, $iTimeout)
    Return SetError(@error, @extended, $pane)
EndFunc
