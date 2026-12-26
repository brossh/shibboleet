#include-once
; Whole steps with any control: wait, bring on screen, press, fill in, choose, answer.
#include "Input.au3"

; Until a control is there. One that has just come may still be on its way to its place, as
; everything in a new dialog, and a click would miss it: then this waits until it stands still.
Func _Shiba_WaitElement($sPath, $iTimeout = 5000)
    Local $timer = TimerInit(), $h, $err, $new = False
    Do
        $h = _Shiba_Control($sPath)
        $err = @error
        If Not $err Then
            If $new Then __ShibaSettle($sPath, $h)
            Return $h
        EndIf
        $new = True
        If $err <> 3 Then Return SetError($err, 0, 0)
        Sleep(25)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, 0)
EndFunc

Func __ShibaSettle($sPath, ByRef $h, $iStill = 4)
    Local $last = "", $still = 0, $place, $now
    For $i = 1 To 40
        $place = WinGetPos($h)
        If Not IsArray($place) Then
            ; Windows are made anew when much changes.
            $h = _Shiba_Control($sPath)
            If @error Then Return
            $still = 0
        Else
            $now = $place[0] & "," & $place[1] & "," & $place[2] & "," & $place[3]
            $still = $now == $last ? $still + 1 : 0
            $last = $now
            If $still >= $iStill Then Return
        EndIf
        Sleep(30)
    Next
EndFunc

; Until a control is gone. A menu or a dialog that is fading away still swallows a click,
; so this gives it a moment more.
Func _Shiba_WaitGone($sPath, $iTimeout = 5000)
    Local $timer = TimerInit(), $err
    Do
        _Shiba_Control($sPath)
        $err = @error
        If $err = 3 Then
            Sleep(200)
            Return True
        EndIf
        If $err Then Return SetError($err, 0, False)
        Sleep(25)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Turns the wheel over $sList until $sPath is on screen. Negative notches go down, or to the
; right with $bSideways, which the row of tabs and wide tables need.
Func _Shiba_ScrollTo($sList, $sPath, $notches = -2, $iSteps = 60, $bSideways = False)
    If Not IsInt($iSteps) Or $iSteps < 1 Or $iSteps > 1000 Then Return SetError(2, 0, False)
    For $n = 0 To $iSteps
        If _Shiba_IsAvailable($sPath) Then Return True
        If @error And @error <> 3 Then Return SetError(@error, 0, False)
        If Not _Shiba_Scroll($sList, $notches, $bSideways) Then Return SetError(@error, 0, False)
        ; The list glides to its new place.
        Sleep(260)
    Next
    Return SetError(4, 0, False)
EndFunc

; Clicks only when it is needed, and waits for the program to agree.
Func _Shiba_SetChecked($sPath, $bOn = True)
    Local $on = _Shiba_IsChecked($sPath)
    If @error Then Return SetError(@error, 0, False)
    If $on = ($bOn = True) Then Return True
    If Not _Shiba_Click($sPath) Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(40)
        $on = _Shiba_IsChecked($sPath)
        If Not @error And $on = ($bOn = True) Then Return True
    Until TimerDiff($timer) > 2000
    Return SetError(4, 0, False)
EndFunc

; A slider or a field with a number.
Func _Shiba_SetNumber($sPath, $nValue)
    If Not IsNumber($nValue) Then Return SetError(2, 0, False)
    Local $el = __ShibaElement($sPath)
    If @error Then Return SetError(@error, @extended, False)
    Local $ptr = 0, $timer = TimerInit()
    If $el.GetCurrentPattern(10003, $ptr) <> 0 Or Not $ptr Then Return SetError(6, 0, False)
    Local $range = ObjCreateInterface($ptr, "{59213F4F-7346-49E5-B120-80555987A148}", "SetValue hresult(double);CurrentValue hresult(double*);")
    If Not IsObj($range) Or $range.SetValue($nValue) <> 0 Then Return SetError(7, 2, False)
    Do
        Sleep(40)
        If Abs(__ShibaProperty($el, 30047) - $nValue) < 0.001 Then Return True
    Until TimerDiff($timer) > 2000
    Return SetError(4, 0, False)
EndFunc

; Opens a list or a menu and clicks one of its entries, given by the path of the entry.
Func _Shiba_Select($sList, $sEntry)
    If Not _Shiba_IsAvailable($sEntry) Then
        If Not _Shiba_Click($sList) Then Return SetError(@error, 0, False)
        If Not _Shiba_WaitElement($sEntry) Then Return SetError(@error, 0, False)
        ; It is where it will stay after the short animation.
        Sleep(150)
    EndIf
    If Not _Shiba_Click($sEntry) Then Return SetError(@error, 0, False)
    ; A list that is fading away still takes the next click. Some menus stay open on purpose.
    _Shiba_WaitGone($sEntry, 600)
    Return True
EndFunc

; Whether a path is a list or a page that scrolls.
Func __ShibaIsArea($sPath)
    Return StringRegExp($sPath, "\.(list|body|tabs_bar|pages|targets|sources|answers|confirm|details?|hidden|attention|disks|processes|versions|difference|changes|paths|done|text|area)$") = 1
EndFunc

; Turns the wheel over whatever holds the control until it can be clicked.
; @error 16: it is there, but switched off. Rows of long lists exist only near the visible
; part: use _Shiba_ScrollTo or the search field of the list for them.
Func _Shiba_Show($sPath)
    If _Shiba_IsAvailable($sPath) Then Return True
    If @error <> 3 Then Return SetError(@error, 0, False)
    If Not _Shiba_IsEnabled($sPath) Then Return SetError(@error ? @error : 16, 0, False)
    Local $rect = _Shiba_GetRect($sPath)
    If @error Then Return SetError(@error, @extended, False)
    ; The areas around it, the smallest first.
    Local $paths = _Shiba_List(), $areas[1][3] = [[0]], $place, $middle = $rect[0] + $rect[2] / 2
    For $i = 1 To $paths[0]
        If Not __ShibaIsArea($paths[$i]) Then ContinueLoop
        $place = WinGetPos(_Shiba_Control($paths[$i]))
        If Not IsArray($place) Or $middle < $place[0] Or $middle > $place[0] + $place[2] Then ContinueLoop
        $areas[0][0] += 1
        ReDim $areas[$areas[0][0] + 1][3]
        Local $size = $place[2] * $place[3], $at = $areas[0][0]
        While $at > 1 And $areas[$at - 1][1] > $size
            $areas[$at][0] = $areas[$at - 1][0]
            $areas[$at][1] = $areas[$at - 1][1]
            $areas[$at][2] = $areas[$at - 1][2]
            $at -= 1
        WEnd
        $areas[$at][0] = $paths[$i]
        $areas[$at][1] = $size
        $areas[$at][2] = $place[1] + $place[3] / 2
    Next
    Local $before, $away, $still
    For $i = 1 To $areas[0][0]
        $still = 0
        For $step = 1 To 80
            $before = $rect[1]
            $away = $rect[1] + $rect[3] / 2 - $areas[$i][2]
            If Not _Shiba_Scroll($areas[$i][0], ($away > 0 ? -1 : 1) * (Abs($away) > 900 ? 5 : (Abs($away) > 400 ? 2 : 1))) Then
                If @error = 5 Then Return SetError(5, 0, False)
                ExitLoop
            EndIf
            ; It glides to its new place.
            Sleep(220)
            If _Shiba_IsAvailable($sPath) Then
                Sleep(80)
                Return True
            EndIf
            $rect = _Shiba_GetRect($sPath)
            If @error Then Return SetError(@error, @extended, False)
            $still = (Abs($rect[1] - $before) < 1) ? $still + 1 : 0
            If $still = 2 Then ExitLoop
        Next
    Next
    Return SetError(4, 0, False)
EndFunc

; Waits for a control, brings it on screen and clicks it. This is the click to use in scripts.
Func _Shiba_Press($sPath, $iTimeout = 5000)
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    Local $timer = TimerInit(), $err
    Do
        If _Shiba_Show($sPath) Then
            ; What a dialog has just brought moves for a moment yet.
            Local $h = _Shiba_Control($sPath)
            __ShibaSettle($sPath, $h, 2)
            If _Shiba_Click($sPath) Then Return True
            $err = @error
        Else
            $err = @error
        EndIf
        If $err <> 3 And $err <> 16 And $err <> 4 Then Return SetError($err, 0, False)
        Sleep(50)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError($err, 0, False)
EndFunc

; Fills in any control: the text of a field, True or False for a box, a number for a slider,
; the last word of the entry for a list ("xterm" for terminal.protocol.xterm).
Func _Shiba_Fill($sPath, $vValue)
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    If Not _Shiba_WaitDescribed($sPath) Then Return SetError(@error, 0, False)
    If Not _Shiba_Show($sPath) Then Return SetError(@error, @extended, False)
    Local $info = _Shiba_Element($sPath), $ok
    If @error Then Return SetError(@error, @extended, False)
    Switch $info[2]
        Case "edit"
            If String($info[5]) == String($vValue) Then Return True
            $ok = _Shiba_SetText($sPath, String($vValue), StringInStr(String($vValue), @LF) > 0)
        Case "password"
            Return SetError(6, 0, False)
        Case "slider", "spinner"
            $ok = _Shiba_SetNumber($sPath, Number($vValue))
        Case "combo"
            If Not StringRegExp($vValue, "^[A-Za-z0-9_]+$") Then Return SetError(2, 0, False)
            $ok = _Shiba_Select($sPath, $sPath & "." & StringLower($vValue))
        Case Else
            If $info[4] = "" Then Return SetError(14, 0, False)
            $ok = _Shiba_SetChecked($sPath, $vValue = True)
    EndSwitch
    Return SetError(@error, @extended, $ok)
EndFunc

; The same for many: [n][0] = path, [n][1] = value. Stops at the first one that fails,
; its number is in @extended.
Func _Shiba_FillForm(Const ByRef $aFields)
    If UBound($aFields, 0) <> 2 Or UBound($aFields, 2) < 2 Then Return SetError(2, 0, False)
    For $i = 0 To UBound($aFields) - 1
        If Not _Shiba_Fill($aFields[$i][0], $aFields[$i][1]) Then Return SetError(@error, $i, False)
    Next
    Return True
EndFunc

; Until the control is part of the page, visible or not, enabled or not.
Func _Shiba_WaitDescribed($sPath, $iTimeout = 5000)
    __ShibaElement($sPath, $iTimeout)
    If @error Then Return SetError(@error = 3 ? 4 : @error, @extended, False)
    Return True
EndFunc

; Until a control can be used (True) or not any more (False), for buttons that wake up later.
Func _Shiba_WaitEnabled($sPath, $bOn = True, $iTimeout = 5000)
    Local $timer = TimerInit()
    Do
        If _Shiba_IsEnabled($sPath) = $bOn And Not @error Then Return True
        If @error And @error <> 3 Then Return SetError(@error, 0, False)
        Sleep(40)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Until the value of a control is exactly this.
Func _Shiba_WaitValue($sPath, $vValue, $iTimeout = 5000)
    Local $timer = TimerInit(), $now
    Do
        $now = _Shiba_GetValue($sPath)
        If Not @error And String($now) == String($vValue) Then Return True
        If @error And @error <> 3 Then Return SetError(@error, 0, False)
        Sleep(40)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Opens a menu and chooses in it; $sInner is an entry of the menu that opens behind $sEntry.
Func _Shiba_Menu($sButton, $sEntry, $sInner = "")
    If Not _Shiba_Press($sButton) Then Return SetError(@error, 0, False)
    Local $result = __ShibaMenuEntry($sEntry, $sInner)
    Return SetError(@error, @extended, $result)
EndFunc

; The same for the menu that the right button opens over $sPath.
Func _Shiba_ContextMenu($sPath, $sEntry, $sInner = "")
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    If Not _Shiba_Show($sPath) Then Return SetError(@error, 0, False)
    If Not _Shiba_RightClick($sPath) Then Return SetError(@error, 0, False)
    Local $result = __ShibaMenuEntry($sEntry, $sInner)
    Return SetError(@error, @extended, $result)
EndFunc

Func __ShibaMenuEntry($sEntry, $sInner)
    Local $err = 0, $last = $sEntry
    If _Shiba_WaitDescribed($sEntry, 2500) Then
        ; It is where it will stay after the short animation.
        Sleep(150)
        If Not _Shiba_Press($sEntry, 600) Then $err = @error
        If Not $err And $sInner <> "" Then
            $last = $sInner
            If Not _Shiba_WaitDescribed($sInner, 2500) Then $err = @error
            Sleep(150)
            If Not $err And Not _Shiba_Press($sInner, 600) Then $err = @error
        EndIf
    Else
        $err = @error
    EndIf
    If $err Then
        ; No menu is left open behind a failure.
        _Shiba_Key("{ESC}")
        If $sInner <> "" Then _Shiba_Key("{ESC}")
        Sleep(200)
        Return SetError($err, 0, False)
    EndIf
    _Shiba_WaitGone($last, 600)
    Return True
EndFunc

; Closes the dialog in front with its cross.
Func _Shiba_DialogClose($iTimeout = 3000)
    Local $path = _Shiba_IsAvailable("dialog.2.close") ? "dialog.2.close" : "dialog.close"
    If Not _Shiba_Press($path, 1000) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone($path, $iTimeout)
    Return SetError(@error, 0, $ok)
EndFunc

; What the program is asking right now, or "" when it asks nothing:
; vault, host_key, host_key_changed, password, key_password, command, run_many, way_back, agent,
; unsaved, logout, delete, transfer, paste, confirm.
Func _Shiba_Question()
    Local Static $signs[15][2] = [["^vault\.unlock$", "vault"], ["^dialog\.host_key_dialog\.cancel$", "host_key_changed"], ["^host_key\.cancel$", "host_key"], _
        ["^auth\.cancel$", "password"], ["^key_login\.cancel$", "key_password"], ["terminal\.ask_about_command\.do_not_run$", "command"], _
        ["(^|\.)(way_back_ui\.(ask_before_leaving\.cancel|do_not_run)|safety\.cancel)$", "way_back"], ["^app\.run_many\.confirm_run_many\.do_not_run$", "run_many"], ["^review\.reject$", "agent"], ["^app\.dirty_close_window\.keep_editing$", "unsaved"], _
        ["^logout\.cancel$", "logout"], ["^profiles\.delete\.cancel$", "delete"], ["sftp_ui\.queue\.(transfer|folder)_conflict_ui\.decide_later$", "transfer"], ["(^|\.)paste\.cancel$", "paste"], ["(^|\.)dialogs\.confirm\.cancel$", "confirm"]]
    Local $paths = _Shiba_List()
    If @error Then Return SetError(@error, 0, "")
    For $n = 0 To UBound($signs) - 1
        For $i = 1 To $paths[0]
            If StringRegExp($paths[$i], $signs[$n][0]) Then Return $signs[$n][1]
        Next
    Next
    Return ""
EndFunc

; The lines on screen that say what is wrong, one below the other; "" when there are none.
; After a function that failed they often tell why.
Func _Shiba_Problems()
    Local $rows = _Shiba_Elements("problem."), $text = ""
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $rows[0][0]
        If $rows[$i][1] <> "" Then $text &= ($text = "" ? "" : @LF) & $rows[$i][1]
    Next
    Return $text
EndFunc
