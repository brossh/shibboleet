#include-once
; The program itself: start, tools, log, notifications, agents, exit.
#include "Action.au3"

; Starts the program, waits for its window and attaches to it. Returns the process number.
; A locked vault is not an error: see _Shiba_IsLocked and _Shiba_WaitUnlocked.
Func _Shiba_Start($sProgram, $sArguments = "", $iTimeout = 30000)
    If Not FileExists($sProgram) Then Return SetError(2, 0, 0)
    Local $pid = Run('"' & $sProgram & '" ' & $sArguments)
    If Not $pid Then Return SetError(1, 0, 0)
    If Not _Shiba_AttachProgram($pid, $iTimeout) Then Return SetError(@error, 0, $pid)
    Return $pid
EndFunc

; Attaches to the main window of a running program.
Func _Shiba_AttachProgram($iProcess, $iTimeout = 5000)
    Local $timer = TimerInit(), $windows
    Do
        $windows = _Shiba_Windows($iProcess)
        For $i = 1 To $windows[0]
            If Not _Shiba_Attach($windows[$i]) Then ContinueLoop
            If (_Shiba_IsAvailable("header.tools") Or _Shiba_IsAvailable("vault.unlock") Or _Shiba_IsAvailable("workspace.tabs")) And _Shiba_Activate() Then Return True
        Next
        If Not ProcessExists($iProcess) Then ExitLoop
        Sleep(100)
    Until TimerDiff($timer) >= $iTimeout
    $__ShibaWindow = 0
    Return SetError(ProcessExists($iProcess) ? 4 : 1, 0, False)
EndFunc

; Attaches to the window that has this control: a tab may have moved to a window of its own.
Func _Shiba_AttachTo($sPath, $iProcess = 0)
    Local $before = $__ShibaWindow
    If Not $iProcess Then $iProcess = WinGetProcess($before)
    If $iProcess <= 0 Then Return SetError(1, 0, False)
    Local $windows = _Shiba_Windows($iProcess)
    For $i = 1 To $windows[0]
        If _Shiba_Attach($windows[$i]) And _Shiba_IsAvailable($sPath) And _Shiba_Activate() Then Return True
    Next
    $__ShibaWindow = $before
    Return SetError(3, 0, False)
EndFunc

; The master password is for a person: a script can only wait for it.
Func _Shiba_IsLocked()
    Local $locked = _Shiba_IsAvailable("vault.unlock")
    Return SetError(@error = 3 ? 0 : @error, 0, $locked)
EndFunc

Func _Shiba_WaitUnlocked($iTimeout = 120000)
    Local $timer = TimerInit()
    Do
        If _Shiba_IsAvailable("header.tools") Then Return True
        If @error = 1 Then Return SetError(1, 0, False)
        Sleep(200)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; One entry of the menus above: serial_connection, telnet_connection, open_remote_filesystem,
; network_scanner, import_servers, sync, workspaces, run_many, journal, clipboard_history,
; about_shibboleet; load_profile, save_profile_as, reset_profile, profile_bundles, scan_folder_for_profiles.
Func _Shiba_ToolOpen($sTool)
    If Not StringRegExp($sTool, "^[a-z_]+$") Then Return SetError(2, 0, False)
    Local $button = StringRegExp($sTool, "^(new_profile|load_profile|save_profile_as|reset_profile|profile_bundles|scan_folder_for_profiles)$") ? "header.profile" : "header.tools"
    Local $ok = _Shiba_Menu($button, "menu." & $sTool)
    Return SetError(@error, @extended, $ok)
EndFunc

; How many servers are connected, as the bottom strip says it, in the language of the program.
Func _Shiba_Status()
    Local $text = _Shiba_GetName("status.connection")
    Return SetError(@error, @extended, $text)
EndFunc

; Opens or closes the log at the bottom.
Func _Shiba_LogShow($bOn = True)
    Local $open = _Shiba_IsAvailable("log.list")
    If @error = 1 Then Return SetError(1, 0, False)
    If $open = ($bOn = True) Then Return True
    If Not _Shiba_Press("app.status.log_preview.log") Then Return SetError(@error, 0, False)
    Local $ok = $bOn ? _Shiba_WaitElement("log.list") <> 0 : _Shiba_WaitGone("log.list")
    Return SetError(@error, 0, $ok)
EndFunc

; What the log shows now: [0][0] = count, [n][0] = number, [n][1] = info, warning or error,
; [n][2] = text. The log is opened if needed.
Func _Shiba_LogRead($sLevel = "")
    If Not StringRegExp($sLevel, "^(info|warning|error)?$") Then Return SetError(2, 0, 0)
    If Not _Shiba_LogShow() Then Return SetError(@error, 0, 0)
    Local $list[1][3] = [[0]], $rows = _Shiba_Elements("log.entry."), $parts
    If @error Then Return SetError(@error, @extended, 0)
    For $i = 1 To $rows[0][0]
        $parts = StringSplit($rows[$i][0], ".", 2)
        If $sLevel <> "" And $parts[3] <> $sLevel Then ContinueLoop
        $list[0][0] += 1
        ReDim $list[$list[0][0] + 1][3]
        $list[$list[0][0]][0] = Number($parts[2])
        $list[$list[0][0]][1] = $parts[3]
        $list[$list[0][0]][2] = $rows[$i][1]
    Next
    Return $list
EndFunc

; Shows only lines with this text; "" shows all.
Func _Shiba_LogFilter($sText)
    If Not _Shiba_LogShow() Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill("app.status.log_preview.log_filter_text", $sText)
    Return SetError(@error, @extended, $ok)
EndFunc

; Waits for a line of the log that holds this text and returns the line.
Func _Shiba_LogWait($sText, $iTimeout = 10000)
    If $sText = "" Then Return SetError(2, 0, "")
    Local $timer = TimerInit(), $list
    Do
        $list = _Shiba_LogRead()
        If @error And @error <> 7 Then Return SetError(@error, 0, "")
        If IsArray($list) Then
            For $i = $list[0][0] To 1 Step -1
                If StringInStr($list[$i][2], $sText, 1) Then Return $list[$i][2]
            Next
        EndIf
        Sleep(150)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; Messages in the corner: [0] = count, then their texts.
Func _Shiba_NotificationList()
    Local $rows = _Shiba_Elements("notification."), $list[1] = [0]
    If @error Then Return SetError(@error, @extended, 0)
    For $i = 1 To $rows[0][0]
        If StringRight($rows[$i][0], 5) <> ".text" Then ContinueLoop
        $list[0] += 1
        ReDim $list[$list[0] + 1]
        $list[$list[0]] = $rows[$i][1]
    Next
    Return $list
EndFunc

Func _Shiba_NotificationsClose()
    Local $paths
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    For $n = 1 To 20
        $paths = _Shiba_List("notification.")
        If @error Then Return SetError(@error, 0, False)
        Local $close = ""
        For $i = 1 To $paths[0]
            If StringRight($paths[$i], 6) = ".close" Then $close = $paths[$i]
        Next
        If $close = "" Then Return True
        _Shiba_Click($close)
        _Shiba_WaitGone($close, 1500)
    Next
    Return SetError(4, 0, False)
EndFunc

; Every AI agent waits while this is on. Requests of agents are answered by a person only:
; there is no function for that on purpose.
Func _Shiba_AgentsPause()
    Local $ok = _Shiba_Press("agents.pause")
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_AgentsPanel($bOn = True)
    Local $ok = _Shiba_Fill("agents.panel", $bOn)
    Return SetError(@error, @extended, $ok)
EndFunc

; Leaves the program through its menu. @error 15: it asks about unsaved changes, connections
; or transfers, and _Shiba_Question says which.
Func _Shiba_Exit($iTimeout = 8000)
    Local $pid = WinGetProcess($__ShibaWindow)
    If $pid <= 0 Then Return SetError(1, 0, False)
    If Not _Shiba_Press("header.tools") Or Not _Shiba_WaitDescribed("menu.exit_shibboleet") Then Return SetError(@error, 0, False)
    Sleep(150)
    If Not _Shiba_Press("menu.exit_shibboleet") Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        If Not ProcessExists($pid) Then
            $__ShibaWindow = 0
            Return True
        EndIf
        If _Shiba_Question() <> "" Then Return SetError(15, 0, False)
        Sleep(100)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc
