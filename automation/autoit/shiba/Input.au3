#include-once
; The mouse, the wheel, the keyboard and the text of fields. Nothing here waits for a result.
#include "Element.au3"

; The middle of a control in the client area of the window. egui handles input on the parent.
Func __ShibaPoint($sPath)
    Local $h = _Shiba_Control($sPath)
    If @error Then Return SetError(@error, 0, 0)
    Local $p = ControlGetPos($__ShibaWindow, "", $h)
    If @error Or Not IsArray($p) Then Return SetError(3, 0, 0)
    If Not WinActive($__ShibaWindow) Then Return SetError(5, 0, 0)
    Local $xy[2] = [$p[0] + Int($p[2]/2), $p[1] + Int($p[3]/2)]
    Return $xy
EndFunc

Func __ShibaPost($iMessage, $iButtons, $x, $y)
    Local $xy = BitOR(BitAND($x, 65535), BitShift($y, -16))
    Local $sent = DllCall("user32.dll", "bool", "PostMessageW", "hwnd", $__ShibaWindow, "uint", $iMessage, "wparam", $iButtons, "lparam", $xy)
    If @error Or Not $sent[0] Then Return SetError(5, 0, False)
    Return True
EndFunc

; The real pointer goes to the control and stays there, as with MouseClick. Were it somewhere
; else, Windows would report that place, or that the pointer has left, in the middle of a click.
Func __ShibaPointer($x, $y)
    Local $corner = DllStructCreate("long x;long y")
    Local $ok = DllCall("user32.dll", "bool", "ClientToScreen", "hwnd", $__ShibaWindow, "struct*", $corner)
    If @error Or Not $ok[0] Then Return SetError(5, 1, False)
    Local $mode = Opt("MouseCoordMode", 1)
    MouseMove(DllStructGetData($corner, "x") + $x, DllStructGetData($corner, "y") + $y, 0)
    Opt("MouseCoordMode", $mode)
    Sleep(40)
    Return True
EndFunc

Func __ShibaPress($sPath, $iDown, $iButtons, $iTimes)
    Local $xy = __ShibaPoint($sPath)
    If @error Then Return SetError(@error, 0, False)
    ; winit uses the last WM_MOUSEMOVE for button events.
    If Not __ShibaPointer($xy[0], $xy[1]) Then Return SetError(5, 0, False)
    For $n = 1 To $iTimes
        If Not __ShibaPost(0x0200, 0, $xy[0], $xy[1]) Then Return SetError(5, 0, False)
        If Not __ShibaPost($iDown, $iButtons, $xy[0], $xy[1]) Then Return SetError(5, 0, False)
        If Not __ShibaPost($iDown + 1, 0, $xy[0], $xy[1]) Then Return SetError(5, 0, False)
    Next
    Sleep(50)
    Return True
EndFunc

; $bCtrl holds the Ctrl key: one more row for what is chosen already.
Func _Shiba_Click($sPath, $bCtrl = False)
    If $bCtrl Then
        If Not WinActive($__ShibaWindow) Then Return SetError(5, 0, False)
        Send("{CTRLDOWN}")
        Sleep(60)
    EndIf
    Local $ok = __ShibaPress($sPath, 0x0201, 1, 1), $err = @error
    If $bCtrl Then
        Sleep(60)
        Send("{CTRLUP}")
    EndIf
    Return SetError($err, 0, $ok)
EndFunc

; Opens the context menu of a row, a tab or a terminal.
Func _Shiba_RightClick($sPath)
    Local $ok = __ShibaPress($sPath, 0x0204, 2, 1)
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_DoubleClick($sPath)
    Local $ok = __ShibaPress($sPath, 0x0201, 1, 2)
    Return SetError(@error, 0, $ok)
EndFunc

; Holds the left button from the middle of a control and lets go $dx, $dy pixels from there:
; dividers, sliders, scroll bars, titles of dialogs.
Func _Shiba_Drag($sPath, $dx, $dy)
    If Not IsInt($dx) Or Not IsInt($dy) Then Return SetError(2, 0, False)
    Local $xy = __ShibaPoint($sPath)
    If @error Then Return SetError(@error, 0, False)
    Local $ok = __ShibaDrag($xy[0], $xy[1], $xy[0] + $dx, $xy[1] + $dy)
    Return SetError(@error, 0, $ok)
EndFunc

; Drops one control on another: a file on the other panel, a pane on another pane.
Func _Shiba_DragTo($sFrom, $sTo)
    Local $a = __ShibaPoint($sFrom)
    If @error Then Return SetError(@error, 0, False)
    Local $b = __ShibaPoint($sTo)
    If @error Then Return SetError(@error, 0, False)
    Local $ok = __ShibaDrag($a[0], $a[1], $b[0], $b[1])
    Return SetError(@error, 0, $ok)
EndFunc

; A drag needs the real pointer: Windows reports its place again whenever something moves
; below it, and posted messages would jump back and forth.
Func __ShibaDrag($x0, $y0, $x1, $y1)
    Local Const $steps = 10
    Local $corner = DllStructCreate("long x;long y"), $ok = DllCall("user32.dll", "bool", "ClientToScreen", "hwnd", $__ShibaWindow, "struct*", $corner)
    If @error Or Not $ok[0] Then Return SetError(5, 1, False)
    Local $left = DllStructGetData($corner, "x"), $top = DllStructGetData($corner, "y")
    ; Another window in front of the first point would get the button instead.
    DllStructSetData($corner, "x", $left + $x0)
    DllStructSetData($corner, "y", $top + $y0)
    Local $below = DllCall("user32.dll", "hwnd", "WindowFromPoint", "struct", $corner)
    If @error Then Return SetError(5, 2, False)
    Local $root = DllCall("user32.dll", "hwnd", "GetAncestor", "hwnd", $below[0], "uint", 2)
    If @error Or $root[0] <> $__ShibaWindow Then Return SetError(5, 3, False)
    Local $mode = Opt("MouseCoordMode", 1)
    MouseMove($left + $x0, $top + $y0, 0)
    Sleep(60)
    MouseDown("primary")
    Sleep(60)
    For $n = 1 To $steps
        MouseMove($left + $x0 + Int(($x1 - $x0) * $n / $steps), $top + $y0 + Int(($y1 - $y0) * $n / $steps), 0)
        Sleep(30)
    Next
    Sleep(80)
    MouseUp("primary")
    Opt("MouseCoordMode", $mode)
    Return True
EndFunc

; Positive notches scroll up. WM_MOUSEWHEEL uses screen coordinates.
Func _Shiba_Scroll($sPath, $notches, $bSideways = False)
    If Not IsInt($notches) Or $notches = 0 Or Abs($notches) > 100 Then Return SetError(2, 0, False)
    Local $h = _Shiba_Control($sPath)
    If @error Then Return SetError(@error, 0, False)
    Local $p = ControlGetPos($__ShibaWindow, "", $h)
    If @error Or Not IsArray($p) Then Return SetError(3, 0, False)
    If Not WinActive($__ShibaWindow) Then Return SetError(5, 0, False)
    Local $x = $p[0] + Int($p[2]/2), $y = $p[1] + Int($p[3]/2)
    Local $pt = DllStructCreate("long x;long y")
    DllStructSetData($pt, "x", $x)
    DllStructSetData($pt, "y", $y)
    Local $ok = DllCall("user32.dll", "bool", "ClientToScreen", "hwnd", $__ShibaWindow, "struct*", $pt)
    If @error Or Not $ok[0] Then Return SetError(5, 1, False)
    If Not __ShibaPointer($x, $y) Then Return SetError(5, 1, False)
    $ok = DllCall("user32.dll", "bool", "PostMessageW", "hwnd", $__ShibaWindow, "uint", 0x0200, "wparam", 0, "lparam", BitOR($x, BitShift($y, -16)))
    If @error Or Not $ok[0] Then Return SetError(5, 2, False)
    Local $xy = BitOR(BitAND(65535, DllStructGetData($pt, "x")), BitShift(DllStructGetData($pt, "y"), -16))
    $ok = DllCall("user32.dll", "bool", "PostMessageW", "hwnd", $__ShibaWindow, "uint", $bSideways ? 0x020E : 0x020A, "wparam", BitShift(120 * ($bSideways ? -$notches : $notches), -16), "lparam", $xy)
    If @error Or Not $ok[0] Then Return SetError(5, 3, False)
    Return True
EndFunc

; One key for the active window. Text goes through _Shiba_SetText or _Shiba_TerminalType.
Func _Shiba_Key($sKey)
    If Not StringRegExp($sKey, "^[\^+]{0,2}\{(ENTER|ESC|TAB|SPACE|UP|DOWN|LEFT|RIGHT|HOME|END|PGUP|PGDN|DEL|BS|F([1-9]|1[0-2]))\}$") Then Return SetError(2, 0, False)
    If Not $__ShibaWindow Or Not WinExists($__ShibaWindow) Then Return SetError(1, 0, False)
    If Not WinActive($__ShibaWindow) Then Return SetError(5, 0, False)
    Send($sKey)
    Return True
EndFunc

Func __ShibaFocused($sPath)
    Local $ptr = 0, $id = "", $process = 0
    If Not WinActive($__ShibaWindow) Or Not __ShibaInit() Then Return False
    If $__ShibaUIA.GetFocusedElement($ptr) <> 0 Or Not $ptr Then Return False
    Local $el = ObjCreateInterface($ptr, $__ShibaElementIID, __ShibaElementTag())
    If Not IsObj($el) Or $el.CurrentProcessId($process) <> 0 Or $process <> WinGetProcess($__ShibaWindow) Then Return False
    Return $el.CurrentAutomationId($id) = 0 And $id = "shiba." & $sPath
EndFunc

Func __ShibaFocusedValue($sPath)
    Local $ptr = 0, $value = 0, $id = "", $process = 0
    If Not WinActive($__ShibaWindow) Or Not IsObj($__ShibaUIA) Then Return 0
    If $__ShibaUIA.GetFocusedElement($ptr) <> 0 Or Not $ptr Then Return 0
    Local $tag = __ShibaUnused(13, "BeforePattern") & "GetCurrentPattern hresult(int;ptr*);" & __ShibaUnused(3, "BeforePid") & "CurrentProcessId hresult(int*);" & __ShibaUnused(8, "BeforeId") & "CurrentAutomationId hresult(bstr*);"
    Local $el = ObjCreateInterface($ptr, $__ShibaElementIID, $tag)
    If Not IsObj($el) Then Return 0
    If $el.CurrentProcessId($process) <> 0 Or $process <> WinGetProcess($__ShibaWindow) Then Return 0
    If $el.CurrentAutomationId($id) <> 0 Or $id <> "shiba." & $sPath Then Return 0
    If $el.GetCurrentPattern(10002, $value) <> 0 Or Not $value Then Return 0
    Return ObjCreateInterface($value, $__ShibaValueIID, "SetValue hresult(wstr);CurrentValue hresult(bstr*);")
EndFunc

; Replaces the text of a field. Secrets are refused: a person types them. $bLines allows
; several lines, for fields that take them.
Func _Shiba_SetText($sPath, $sText, $bLines = False)
    If __ShibaSecret($sPath) Then Return SetError(6, 0, False)
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, False)
    If $info[2] <> "edit" Then Return SetError(6, 1, False)
    If Not $info[3] Then Return SetError(3, 0, False)
    If $bLines Then $sText = StringReplace($sText, @CRLF, @LF)
    If StringRegExp($bLines ? StringRegExpReplace($sText, "[\n\t]", "") : $sText, "[[:cntrl:]]") Then Return SetError(2, 0, False)
    If Not _Shiba_Click($sPath) Then Return SetError(@error, 0, False)
    Local $timer = TimerInit(), $pattern, $current = ""
    Do
        Sleep(40)
        $pattern = __ShibaFocusedValue($sPath)
        If IsObj($pattern) Then ExitLoop
    Until TimerDiff($timer) > 2000
    If Not IsObj($pattern) Then Return SetError(7, 1, False)
    If $pattern.SetValue($sText) <> 0 Then Return SetError(7, 2, False)
    $timer = TimerInit()
    Do
        Sleep(40)
        If $pattern.CurrentValue($current) = 0 And StringReplace($current, @CRLF, @LF) == $sText Then Return True
    Until TimerDiff($timer) > 2000
    Return SetError(7, 3, False)
EndFunc
