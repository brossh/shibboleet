#include-once
; What is on screen: finding controls by name and reading their names, values and states.
#include "Window.au3"

Global $__ShibaUIA = 0
Global Const $__ShibaElementIID = "{D22108AA-8AC5-49A5-837B-37BBB3D7591E}"
Global Const $__ShibaValueIID = "{A94CD8B1-0844-4CD6-9D2D-640537AB39E9}"

; Keep unused COM slots in vtable order. IUnknown is supplied by AutoIt.
Func __ShibaUnused($iCount, $sPrefix)
    Local $tag = ""
    For $n = 1 To $iCount
        $tag &= $sPrefix & $n & " hresult();"
    Next
    Return $tag
EndFunc

Func __ShibaInit()
    If IsObj($__ShibaUIA) Then Return True
    Local $tag = __ShibaUnused(3, "BeforeWindow") & "ElementFromHandle hresult(hwnd;ptr*);" & __ShibaUnused(1, "Point") & "GetFocusedElement hresult(ptr*);"
    $tag &= __ShibaUnused(12, "BeforeTrue") & "CreateTrueCondition hresult(ptr*);" & __ShibaUnused(1, "FalseCondition") & "CreatePropertyCondition hresult(int;variant;ptr*);"
    $__ShibaUIA = ObjCreateInterface("{FF48DBA4-60EF-4201-AA87-54103EEF594E}", "{30CBE57D-D9D0-452A-AB13-7AC5AC4825EE}", $tag)
    Return IsObj($__ShibaUIA)
EndFunc

; One slot list of IUIAutomationElement for everything below.
Func __ShibaElementTag()
    Return "SetFocus hresult();" & __ShibaUnused(1, "BeforeFirst") & "FindFirst hresult(int;ptr;ptr*);FindAll hresult(int;ptr;ptr*);" & __ShibaUnused(3, "BeforeProperty") & _
        "GetCurrentPropertyValue hresult(int;variant*);" & __ShibaUnused(5, "BeforePattern") & "GetCurrentPattern hresult(int;ptr*);" & __ShibaUnused(3, "BeforePid") & _
        "CurrentProcessId hresult(int*);CurrentControlType hresult(int*);" & __ShibaUnused(1, "BeforeName") & "CurrentName hresult(bstr*);" & __ShibaUnused(4, "BeforeEnabled") & _
        "CurrentIsEnabled hresult(bool*);CurrentAutomationId hresult(bstr*);"
EndFunc

Func __ShibaProperty($el, $id)
    Local $value = 0
    If $el.GetCurrentPropertyValue($id, $value) <> 0 Then Return SetError(7, 0, 0)
    Return $value
EndFunc

; The UIA element with this name. Unlike a child HWND it is there for disabled controls too.
Func __ShibaElement($sPath, $iTimeout = 700)
    If Not $__ShibaWindow Or Not WinExists($__ShibaWindow) Then Return SetError(1, 0, 0)
    If Not StringRegExp($sPath, "^[a-z][a-z0-9_]*(?:[.][a-z0-9_]+)+$") Then Return SetError(2, 0, 0)
    If Not __ShibaInit() Then Return SetError(7, 0, 0)
    Local $root = 0, $condition = 0, $ptr = 0, $timer = TimerInit()
    If $__ShibaUIA.ElementFromHandle($__ShibaWindow, $root) <> 0 Or Not $root Then Return SetError(7, 1, 0)
    Local $window = ObjCreateInterface($root, $__ShibaElementIID, __ShibaElementTag())
    If $__ShibaUIA.CreatePropertyCondition(30011, "shiba." & $sPath, $condition) <> 0 Or Not $condition Then Return SetError(7, 2, 0)
    Local $owner = ObjCreateInterface($condition, "{352FFBA8-0973-437C-A61F-F64CAFD81DF9}", "Unused hresult();")
    If Not IsObj($owner) Or Not IsObj($window) Then Return SetError(7, 3, 0)
    Do
        ; The first client of a window may be earlier than its tree.
        If $window.FindFirst(4, $condition, $ptr) = 0 And $ptr Then
            Local $el = ObjCreateInterface($ptr, $__ShibaElementIID, __ShibaElementTag())
            If IsObj($el) Then Return $el
        EndIf
        Sleep(50)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(3, 0, 0)
EndFunc

Func __ShibaDescendants()
    If Not $__ShibaWindow Or Not WinExists($__ShibaWindow) Then Return SetError(1, 0, 0)
    If Not __ShibaInit() Then Return SetError(7, 0, 0)
    Local $root = 0, $condition = 0, $array = 0
    If $__ShibaUIA.ElementFromHandle($__ShibaWindow, $root) <> 0 Or Not $root Then Return SetError(7, 1, 0)
    Local $windowElement = ObjCreateInterface($root, $__ShibaElementIID, __ShibaUnused(3, "BeforeFind") & "FindAll hresult(int;ptr;ptr*);")
    If $__ShibaUIA.CreateTrueCondition($condition) <> 0 Or Not $condition Then Return SetError(7, 2, 0)
    Local $owner = ObjCreateInterface($condition, "{352FFBA8-0973-437C-A61F-F64CAFD81DF9}", "Unused hresult();")
    If Not IsObj($owner) Or Not IsObj($windowElement) Then Return SetError(7, 3, 0)
    If $windowElement.FindAll(4, $condition, $array) <> 0 Or Not $array Then Return SetError(7, 4, 0)
    Local $items = ObjCreateInterface($array, "{14314595-B4BC-4055-95F2-58F2E42C9855}", "Length hresult(int*);GetElement hresult(int;ptr*);")
    If Not IsObj($items) Then Return SetError(7, 5, 0)
    Return $items
EndFunc

Func __ShibaType($type)
    Switch $type
        Case 50000
            Return "button"
        Case 50002
            Return "check"
        Case 50003
            Return "combo"
        Case 50004
            Return "edit"
        Case 50005
            Return "link"
        Case 50006
            Return "image"
        Case 50007
            Return "item"
        Case 50008
            Return "list"
        Case 50011
            Return "menu_item"
        Case 50012
            Return "progress"
        Case 50013
            Return "radio"
        Case 50014
            Return "scroll_bar"
        Case 50015
            Return "slider"
        Case 50016
            Return "spinner"
        Case 50019
            Return "tab"
        Case 50020
            Return "text"
    EndSwitch
    Return "other"
EndFunc

; Paths of fields that hold a secret, also while the program shows it in plain text.
Func __ShibaSecret($sPath)
    Return StringRegExp($sPath, "password|passphrase|secret|token|challenge|(^|[._])(pass|pin|confirm|repeat|prompt|answer_\d+)([._]|$)") = 1
EndFunc

; path, name in the language of the program, kind, enabled, state (on, off, mixed or empty), value.
Func __ShibaDescribe($el, $sPath)
    Local $info[6] = [$sPath, "", "other", False, "", ""], $name = "", $type = 0, $enabled = 0
    If $el.CurrentName($name) = 0 Then $info[1] = $name
    If $el.CurrentControlType($type) = 0 Then $info[2] = __ShibaType($type)
    If $el.CurrentIsEnabled($enabled) = 0 Then $info[3] = $enabled <> 0
    If __ShibaProperty($el, 30041) Then
        Switch __ShibaProperty($el, 30086)
            Case 0
                $info[4] = "off"
            Case 1
                $info[4] = "on"
            Case Else
                $info[4] = "mixed"
        EndSwitch
    ElseIf __ShibaProperty($el, 30036) Then
        $info[4] = "off"
        If __ShibaProperty($el, 30079) Then $info[4] = "on"
    EndIf
    If __ShibaProperty($el, 30019) Or __ShibaSecret($sPath) Then
        ; A password is never read, not even its length.
        If $info[2] = "edit" Then $info[2] = "password"
    ElseIf StringRight($sPath, 8) <> ".surface" Then
        If __ShibaProperty($el, 30033) Then
            $info[5] = __ShibaProperty($el, 30047)
        ElseIf __ShibaProperty($el, 30043) Then
            $info[5] = __ShibaProperty($el, 30045)
        EndIf
    EndIf
    Return $info
EndFunc

; The child window of a control that can be used right now. Resolve it again before each use.
Func _Shiba_Control($sPath)
    If Not $__ShibaWindow Or Not WinExists($__ShibaWindow) Then Return SetError(1, 0, 0)
    If Not StringRegExp($sPath, "^[a-z][a-z0-9_]*(?:[.][a-z0-9_]+)+$") Then Return SetError(2, 0, 0)
    Local $h = 0
    While 1
        $h = __ShibaNext($h, "shiba." & $sPath)
        If Not $h Then Return SetError(3, 0, 0)
        If WinGetTitle($h) == "shiba." & $sPath And BitAND(WinGetState($h), 2) Then Return $h
    WEnd
EndFunc

; The next anchor window after $h, with this text if there is one.
Func __ShibaNext($h, $sText = Default)
    Local $next = DllCall("user32.dll", "hwnd", "FindWindowExW", "hwnd", $__ShibaWindow, "hwnd", $h, "wstr", "ShibaAnchor", $sText = Default ? "ptr" : "wstr", $sText = Default ? 0 : $sText)
    If @error Then Return 0
    Return $next[0]
EndFunc

; Whether a control is on screen and can be clicked now.
Func _Shiba_IsAvailable($sPath)
    Local $h = _Shiba_Control($sPath)
    If @error Then Return SetError(@error, 0, False)
    Return $h <> 0
EndFunc

; Result[0] is the number of enabled controls. Dynamic keys are valid only
; while the corresponding instance is mounted. Enumeration order is unspecified.
Func _Shiba_List($sPrefix = "")
    If Not $__ShibaWindow Or Not WinExists($__ShibaWindow) Then Return SetError(1, 0, 0)
    If $sPrefix <> "" And Not StringRegExp($sPrefix, "^[a-z][a-z0-9_.]*$") Then Return SetError(2, 0, 0)
    Local $items[1] = [0], $h = 0, $start = "shiba." & $sPrefix, $text
    While 1
        $h = __ShibaNext($h)
        If Not $h Then ExitLoop
        $text = WinGetTitle($h)
        If Not (StringLeft($text, StringLen($start)) == $start) Or Not BitAND(WinGetState($h), 2) Then ContinueLoop
        $items[0] += 1
        If UBound($items) <= $items[0] Then ReDim $items[$items[0] * 2 + 1]
        $items[$items[0]] = StringTrimLeft($text, 6)
    WEnd
    ReDim $items[$items[0] + 1]
    Return $items
EndFunc

; Everything a script may want to know about one control: see __ShibaDescribe.
Func _Shiba_Element($sPath)
    Local $el = __ShibaElement($sPath)
    If @error Then Return SetError(@error, @extended, 0)
    Local $result = __ShibaDescribe($el, $sPath)
    Return SetError(@error, @extended, $result)
EndFunc

; The same for all named controls that begin with $sPrefix, disabled ones included.
; [0][0] = count, then the six columns of _Shiba_Element.
Func _Shiba_Elements($sPrefix = "")
    If $sPrefix <> "" And Not StringRegExp($sPrefix, "^[a-z][a-z0-9_.]*$") Then Return SetError(2, 0, 0)
    Local $items = __ShibaDescendants()
    If @error Then Return SetError(@error, @extended, 0)
    Local $length = 0, $count = 0, $rows[1][6], $ptr, $el, $id, $info
    If $items.Length($length) <> 0 Then Return SetError(7, 5, 0)
    For $index = 0 To $length - 1
        If $items.GetElement($index, $ptr) <> 0 Or Not $ptr Then ContinueLoop
        $el = ObjCreateInterface($ptr, $__ShibaElementIID, __ShibaElementTag())
        If Not IsObj($el) Or $el.CurrentAutomationId($id) <> 0 Then ContinueLoop
        If StringLeft($id, 6 + StringLen($sPrefix)) <> "shiba." & $sPrefix Then ContinueLoop
        $info = __ShibaDescribe($el, StringTrimLeft($id, 6))
        $count += 1
        ReDim $rows[$count + 1][6]
        For $j = 0 To 5
            $rows[$count][$j] = $info[$j]
        Next
    Next
    $rows[0][0] = $count
    Return $rows
EndFunc

; The path of the one control under $sPrefix whose name or value is exactly $sText.
; Rows have keys that change with every start of the program: look them up by name.
Func _Shiba_Find($sPrefix, $sText)
    If $sText = "" Then Return SetError(2, 0, "")
    Local $rows = _Shiba_Elements($sPrefix)
    If @error Then Return SetError(@error, @extended, "")
    Local $path = ""
    For $i = 1 To $rows[0][0]
        If Not ($rows[$i][1] == $sText) And Not (String($rows[$i][5]) == $sText) Then ContinueLoop
        ; Two of them: the script has to say which.
        If $path <> "" Then Return SetError(3, 1, "")
        $path = $rows[$i][0]
    Next
    If $path = "" Then Return SetError(3, 0, "")
    Return $path
EndFunc

; The name of a control as people read it, or a text that has a path, such as log.last.
Func _Shiba_GetName($sPath)
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, "")
    Return $info[1]
EndFunc

; The text of a field, the number of a slider, the choice of a list.
Func _Shiba_GetValue($sPath)
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, "")
    If $info[2] = "password" Then Return SetError(6, 0, "")
    Return $info[5]
EndFunc

Func _Shiba_IsEnabled($sPath)
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, False)
    Return $info[3]
EndFunc

; A ticked box, a chosen tab, row or radio button. @error 14: it has no such state.
Func _Shiba_IsChecked($sPath)
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, False)
    If $info[4] = "" Then Return SetError(14, 0, False)
    Return $info[4] = "on"
EndFunc

; Where a control is on the screen: left, top, width, height. Also for one that is scrolled
; out of sight.
Func _Shiba_GetRect($sPath)
    Local $el = __ShibaElement($sPath)
    If @error Then Return SetError(@error, @extended, 0)
    Local $rect = __ShibaProperty($el, 30001)
    If Not IsArray($rect) Or UBound($rect) <> 4 Then Return SetError(7, 7, 0)
    Return $rect
EndFunc

; Every plain text of the window, one per line: messages, labels, states. Not what fields hold.
Func _Shiba_PageText()
    Local $items = __ShibaDescendants()
    If @error Then Return SetError(@error, @extended, "")
    Local $length = 0, $ptr = 0, $el, $type = 0, $name = "", $text = ""
    If $items.Length($length) <> 0 Then Return SetError(7, 5, "")
    For $index = 0 To $length - 1
        If $items.GetElement($index, $ptr) <> 0 Or Not $ptr Then ContinueLoop
        $el = ObjCreateInterface($ptr, $__ShibaElementIID, __ShibaElementTag())
        If Not IsObj($el) Or $el.CurrentControlType($type) <> 0 Or $type <> 50020 Then ContinueLoop
        If $el.CurrentName($name) = 0 And $name <> "" Then $text &= $name & @CRLF
    Next
    Return $text
EndFunc
