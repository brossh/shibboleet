#include-once
; The tabs above the page, windows of their own, and saved workspaces.
#include "App.au3"

; Open tabs of this window: [0][0] = count, [n][0] = number for session.N.tab and .close, [n][1] = title.
Func _Shiba_TabList()
    Local $rows = _Shiba_Elements("session.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[1][2] = [[0, ""]], $match
    For $i = 1 To $rows[0][0]
        $match = StringRegExp($rows[$i][0], "^session\.(\d+)\.tab$", 1)
        If Not IsArray($match) Then ContinueLoop
        $list[0][0] += 1
        ReDim $list[$list[0][0] + 1][2]
        $list[$list[0][0]][0] = $match[0]
        $list[$list[0][0]][1] = $rows[$i][1]
        If $list[$list[0][0]][1] = "" Then $list[$list[0][0]][1] = $rows[$i][5]
    Next
    Return $list
EndFunc

; Brings a tab to the front by its number.
Func _Shiba_WindowSelect($iTab)
    Local $path = __ShibaTab($iTab)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Click($path) Then Return SetError(@error, 0, False)
    Sleep(150)
    Return True
EndFunc

; The tab, brought on screen when there are many.
; The tab on screen, or the button that closes it, which stands at its right end.
Func __ShibaTab($iTab, $sPart = "tab")
    If Not StringRegExp(String($iTab), "^\d+$") Then Return SetError(2, 0, "")
    Local $path = "session." & $iTab & "." & $sPart
    If Not _Shiba_Activate() Then Return SetError(@error, 0, "")
    If _Shiba_IsAvailable($path) Then Return $path
    If @error = 1 Then Return SetError(1, 0, "")
    If Not _Shiba_ScrollTo("workspace.tabs_bar", $path, 4, 15, True) And Not _Shiba_ScrollTo("workspace.tabs_bar", $path, -2, 60, True) Then Return SetError(3, 0, "")
    Return $path
EndFunc

; Closes a tab. The connection stays if something else uses it. @error 15: the program asks.
Func _Shiba_WindowClose($iTab, $iTimeout = 5000)
    Local $path = __ShibaTab($iTab, "close")
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Press($path) Then Return SetError(@error, 0, False)
    Local $timer = TimerInit(), $list
    Do
        Sleep(80)
        If _Shiba_Question() <> "" Then Return SetError(15, 0, False)
        $list = _Shiba_TabList()
        If @error Then ContinueLoop
        Local $there = False
        For $i = 1 To $list[0][0]
            If $list[$i][0] = $iTab Then $there = True
        Next
        If Not $there Then Return True
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Moves a tab to a window of its own, attaches to that window and returns it.
; _Shiba_Attach or _Shiba_WindowReturn lead back.
Func _Shiba_WindowDetach($iTab, $iTimeout = 8000)
    Local $path = __ShibaTab($iTab)
    If @error Then Return SetError(@error, 0, 0)
    Local $main = $__ShibaWindow, $pid = WinGetProcess($main), $known = "|", $windows = _Shiba_Windows($pid)
    For $i = 1 To $windows[0]
        $known &= $windows[$i] & "|"
    Next
    If Not _Shiba_ContextMenu($path, "workspace.context.detach") Then Return SetError(@error, 0, 0)
    Local $timer = TimerInit()
    Do
        Sleep(120)
        $windows = _Shiba_Windows($pid)
        For $i = 1 To $windows[0]
            If StringInStr($known, "|" & $windows[$i] & "|") Or Not _Shiba_Attach($windows[$i]) Then ContinueLoop
            If _Shiba_IsAvailable("workspace.attach") And _Shiba_Activate() Then Return $windows[$i]
        Next
        _Shiba_Attach($main)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, 0)
EndFunc

; Puts the attached window back among the tabs and attaches to the main window.
Func _Shiba_WindowReturn($iTimeout = 8000)
    Local $own = $__ShibaWindow, $pid = WinGetProcess($own)
    If Not _Shiba_Press("workspace.attach") Then Return SetError(@error, 0, False)
    If Not WinWaitClose($own, "", $iTimeout / 1000) Then Return SetError(4, 0, False)
    Local $windows, $timer = TimerInit()
    Do
        $windows = _Shiba_Windows($pid)
        For $i = 1 To $windows[0]
            If _Shiba_Attach($windows[$i]) And _Shiba_IsAvailable("workspace.tabs") And _Shiba_Activate() Then Return True
        Next
        Sleep(100)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Hides the list of profiles to give the tabs the whole window.
Func _Shiba_ProfilesHide($bHide = True)
    Local $ok = _Shiba_Fill("workspace.focus", $bHide)
    Return SetError(@error, @extended, $ok)
EndFunc

; Saved sets of tabs: [0][0] = count, [n][0] = key for workspaces.open.KEY, .update. and .delete.,
; [n][1] = name. The window with them stays open.
Func _Shiba_WorkspaceList()
    If Not _Shiba_IsAvailable("app.workplaces.workplaces_window.close") Then
        If Not _Shiba_ToolOpen("workspaces") Or Not _Shiba_WaitElement("app.workplaces.workplaces_window.close") Then Return SetError(@error, 0, 0)
        Sleep(150)
    EndIf
    Local $rows = _Shiba_Elements("workspaces.name.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[$rows[0][0] + 1][2]
    $list[0][0] = $rows[0][0]
    For $i = 1 To $rows[0][0]
        $list[$i][0] = StringTrimLeft($rows[$i][0], 16)
        $list[$i][1] = $rows[$i][1]
    Next
    Return $list
EndFunc

Func __ShibaWorkspace($sName)
    Local $list = _Shiba_WorkspaceList()
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $list[0][0]
        If $list[$i][1] == $sName Then Return $list[$i][0]
    Next
    Return SetError(3, 0, "")
EndFunc

; Closes the window and hands the error of the step before through.
Func __ShibaWorkspacesClose($iError = 0)
    If _Shiba_IsAvailable("app.workplaces.workplaces_window.close") Then
        _Shiba_Click("app.workplaces.workplaces_window.close")
        _Shiba_WaitGone("app.workplaces.workplaces_window.close", 2000)
    EndIf
    Return $iError
EndFunc

; Saves the open tabs under a name, or replaces the set that has it.
Func _Shiba_WorkspaceSave($sName)
    If $sName = "" Then Return SetError(2, 0, False)
    Local $key = __ShibaWorkspace($sName), $err = @error
    If $err = 0 Then
        If Not _Shiba_Press("workspaces.update." & $key) Then Return SetError(__ShibaWorkspacesClose(@error), 0, False)
    ElseIf $err = 3 Then
        If Not _Shiba_Fill("app.workplaces.workplaces_window.name", $sName) Or Not _Shiba_Press("app.workplaces.workplaces_window.save_workspace") Then Return SetError(__ShibaWorkspacesClose(@error), 0, False)
    Else
        Return SetError($err, 0, False)
    EndIf
    Sleep(200)
    __ShibaWorkspace($sName)
    $err = __ShibaWorkspacesClose(@error)
    Return SetError($err, 0, $err = 0)
EndFunc

; Opens all tabs of a set. They connect one after another: look at _Shiba_TabList.
Func _Shiba_WorkspaceOpen($sName)
    Local $key = __ShibaWorkspace($sName)
    If @error Then Return SetError(__ShibaWorkspacesClose(@error), 0, False)
    If Not _Shiba_Press("workspaces.open." & $key) Then Return SetError(__ShibaWorkspacesClose(@error), 0, False)
    Sleep(200)
    __ShibaWorkspacesClose()
    Return True
EndFunc

Func _Shiba_WorkspaceDelete($sName)
    Local $key = __ShibaWorkspace($sName)
    If @error Then Return SetError(__ShibaWorkspacesClose(@error), 0, False)
    If Not _Shiba_Press("workspaces.delete." & $key) Or Not _Shiba_Press("app.workplaces.workplaces_window.delete_workspace") Then Return SetError(__ShibaWorkspacesClose(@error), 0, False)
    Sleep(200)
    __ShibaWorkspace($sName)
    Local $err = __ShibaWorkspacesClose(@error = 3 ? 0 : 4)
    Return SetError($err, 0, $err = 0)
EndFunc
