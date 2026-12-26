#include-once
; The window a script works with. Always one specific window, never one found by a part of a title.
Global $__ShibaWindow = 0

; What @error of every function means. _Shiba_ErrorText says it in words.
Global Const $SHIBA_NO_WINDOW = 1, $SHIBA_BAD_ARGUMENT = 2, $SHIBA_NOT_FOUND = 3, $SHIBA_TIMEOUT = 4, $SHIBA_NOT_ACTIVE = 5
Global Const $SHIBA_REFUSED = 6, $SHIBA_UIA = 7, $SHIBA_PRIVATE = 8, $SHIBA_NO_OUTPUT = 9, $SHIBA_ALTERNATE = 10
Global Const $SHIBA_TOO_LONG = 11, $SHIBA_EXPIRED = 12, $SHIBA_MISSED = 13, $SHIBA_NO_STATE = 14, $SHIBA_NEEDS_PERSON = 15, $SHIBA_DISABLED = 16

; Everything after this works with this window. @error 1: it is no window of the program.
Func _Shiba_Attach($hWindow)
    $__ShibaWindow = 0
    If Not IsHWnd($hWindow) Or Not WinExists($hWindow) Then Return SetError(1, 0, False)
    If Not ControlGetHandle($hWindow, "", "[CLASS:ShibaAnchor; INSTANCE:1]") Then Return SetError(3, 0, False)
    $__ShibaWindow = $hWindow
    Return True
EndFunc

; All windows of the program that have controls: [0] is the number, the rest are HWNDs.
Func _Shiba_Windows($iProcess)
    Local $found[1] = [0], $all = WinList()
    For $i = 1 To $all[0][0]
        If WinGetProcess($all[$i][1]) <> $iProcess Or Not BitAND(WinGetState($all[$i][1]), 2) Then ContinueLoop
        If Not ControlGetHandle($all[$i][1], "", "[CLASS:ShibaAnchor; INSTANCE:1]") Then ContinueLoop
        $found[0] += 1
        ReDim $found[$found[0] + 1]
        $found[$found[0]] = $all[$i][1]
    Next
    Return $found
EndFunc

; An error number in English words.
Func _Shiba_ErrorText($iError)
    Switch $iError
        Case 0
            Return "No error"
        Case 1
            Return "The window is closed or none is attached"
        Case 2
            Return "A wrong argument"
        Case 3
            Return "Not on screen, or more than one"
        Case 4
            Return "It did not happen in time"
        Case 5
            Return "The window is not active, or another one covers it"
        Case 6
            Return "This field cannot be filled in or read by a script"
        Case 7
            Return "UI Automation gave no answer"
        Case 8
            Return "Reading this terminal is switched off"
        Case 9
            Return "No finished command with marks yet"
        Case 10
            Return "A full-screen program is running in the terminal"
        Case 11
            Return "The answer is too long"
        Case 12
            Return "The answer is no longer in the terminal"
        Case 13
            Return "An answer was missed"
        Case 14
            Return "The control has no on and off"
        Case 15
            Return "The program asks something that a person has to answer"
        Case 16
            Return "The control is switched off"
        Case 17
            Return "This server is protected: its terminal cannot be read by a script"
    EndSwitch
    Return "Unknown error " & $iError
EndFunc

; Brings the attached window to the front. Every click needs it there.
Func _Shiba_Activate($iTimeout = 3000)
    If Not $__ShibaWindow Or Not WinExists($__ShibaWindow) Then Return SetError(1, 0, False)
    If WinActive($__ShibaWindow) Then Return True
    If BitAND(WinGetState($__ShibaWindow), 16) Then WinSetState($__ShibaWindow, "", @SW_RESTORE)
    WinActivate($__ShibaWindow)
    Local $timer = TimerInit()
    While Not WinActive($__ShibaWindow)
        If TimerDiff($timer) >= $iTimeout Then Return SetError(5, 0, False)
        Sleep(30)
    WEnd
    ; The click that would wake the window up must not be the one of the script.
    Sleep(120)
    Return True
EndFunc

; The attached window, to come back to it after working with another one.
Func _Shiba_Window()
    Return $__ShibaWindow
EndFunc
