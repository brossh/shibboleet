#include-once
; Panes with a terminal: SSH, WinRM, Telnet, serial. Reading needs the switch in the pane menu.
#include "Action.au3"
#include "Workspace.au3"

; IDs are unsigned 64-bit numbers. Keep the original decimal strings.
; [0][0] = count, [n][0] = session, [n][1] = pane.
Func _Shiba_TerminalList()
    Local $paths = _Shiba_List("session.")
    If @error Then Return SetError(@error, 0, 0)
    Local $items[1][2], $count = 0, $match
    For $j = 1 To $paths[0]
        $match = StringRegExp($paths[$j], "^session\.(\d+)\.terminal\.(\d+)\.surface$", 1)
        If Not IsArray($match) Then ContinueLoop
        $count += 1
        ReDim $items[$count + 1][2]
        $items[$count][0] = $match[0]
        $items[$count][1] = $match[1]
    Next
    $items[0][0] = $count
    Return $items
EndFunc

Func _Shiba_TerminalFocus($iSession, $iPane)
    If Not StringRegExp(String($iSession), "^\d+$") Or Not StringRegExp(String($iPane), "^\d+$") Then Return SetError(2, 0, False)
    If Not _Shiba_Click("session." & $iSession & ".terminal." & $iPane & ".surface") Then Return SetError(@error, 0, False)
    Return True
EndFunc

; Types into one pane the way a person does, after making sure that this pane has the focus.
; Everything the program asks about a command it asks here too. $bEnter runs the line.
Func _Shiba_TerminalType($iSession, $iPane, $sText, $bEnter = False)
    If StringRegExp($sText, "[[:cntrl:]]") Then Return SetError(2, 0, False)
    If Not _Shiba_TerminalFocus($iSession, $iPane) Then Return SetError(@error, 0, False)
    Local $path = "session." & $iSession & ".terminal." & $iPane & ".surface", $timer = TimerInit()
    While Not __ShibaFocused($path)
        If TimerDiff($timer) > 2000 Then Return SetError(5, 1, False)
        Sleep(40)
    WEnd
    If $sText <> "" Then Send($sText, 1)
    If Not __ShibaFocused($path) Then Return SetError(5, 2, False)
    If $bEnter Then Send("{ENTER}")
    Return True
EndFunc

; Read a single frame, without moving focus or touching the clipboard.
Func __ShibaFrame($session, $pane)
    If Not StringRegExp(String($session), "^\d+$") Or Not StringRegExp(String($pane), "^\d+$") Then Return SetError(2, 0, 0)
    Local $frame, $timer = TimerInit()
    Do
        $frame = __ShibaReadFrame($session, $pane)
        If @error <> 7 Or @extended <> 7 Then Return SetError(@error, @extended, $frame)
        ; AccessKit may still be mounting the tree for the first UIA client.
        Sleep(50)
    Until TimerDiff($timer) >= 500
    Return SetError(7, 7, 0)
EndFunc

Func __ShibaReadFrame($session, $pane)
    Local $path = "session." & $session & ".terminal." & $pane & ".surface"
    If Not _Shiba_Control($path) Then Return SetError(@error, 0, 0)
    Local $items = __ShibaDescendants()
    If @error Then Return SetError(@error, @extended, 0)
    Local $length = 0
    If $items.Length($length) <> 0 Then Return SetError(7, 5, 0)
    Local $frame = __ShibaFrameValue($items, $length, $path)
    Return SetError(@error, @extended, $frame)
EndFunc

Func __ShibaFrameValue($items, $length, $path)
    Local $tag = __ShibaUnused(13, "BeforePattern") & "GetCurrentPattern hresult(int;ptr*);" & __ShibaUnused(12, "BeforeId") & "CurrentAutomationId hresult(bstr*);"
    Local $ptr, $el, $id, $value, $pattern, $data, $parts
    For $index = 0 To $length - 1
        If $items.GetElement($index, $ptr) <> 0 Or Not $ptr Then ContinueLoop
        $el = ObjCreateInterface($ptr, $__ShibaElementIID, $tag)
        If Not IsObj($el) Or $el.CurrentAutomationId($id) <> 0 Or $id <> "shiba." & $path Then ContinueLoop
        If $el.GetCurrentPattern(10002, $value) <> 0 Or Not $value Then Return SetError(8, 0, 0)
        $pattern = ObjCreateInterface($value, $__ShibaValueIID, "SetValue hresult(wstr);CurrentValue hresult(bstr*);")
        If Not IsObj($pattern) Or $pattern.CurrentValue($data) <> 0 Then Return SetError(7, 6, 0)
        $parts = StringSplit($data, Chr(31), 2)
        If UBound($parts) <> 6 Or $parts[0] <> "SH1" Then Return SetError(8, 1, 0)
        Return $parts
    Next
    Return SetError(7, 7, 0)
EndFunc

; The last lines of a pane; the number of commands that have ended is in @extended.
Func _Shiba_TerminalRead($session, $pane)
    Local $frame = __ShibaFrame($session, $pane)
    If @error Then Return SetError(@error, @extended, "")
    Return SetExtended(Number($frame[1]), $frame[4])
EndFunc

; Waits for exactly this text on the screen of a pane and returns the screen.
Func _Shiba_WaitText($session, $pane, $text, $timeout = 5000)
    If $text = "" Then Return SetError(2, 0, "")
    Local $timer = TimerInit(), $screen, $err
    Do
        $screen = _Shiba_TerminalRead($session, $pane)
        $err = @error
        If Not $err And StringInStr($screen, $text, 1) Then Return $screen
        If $err And $err <> 7 Then Return SetError($err, 0, "")
        Sleep(100)
    Until TimerDiff($timer) >= $timeout
    Return SetError(4, $err, "")
EndFunc

; The output of the last command that has ended; its number is in @extended.
Func _Shiba_LastOutput($session, $pane, ByRef $status)
    $status = "?"
    Local $frame = __ShibaFrame($session, $pane)
    If @error Then Return SetError(@error, @extended, "")
    Local $seq = Number($frame[1])
    Switch $frame[3]
        Case "ok"
            If $frame[2] <> "?" Then $status = Number($frame[2])
            Return SetExtended($seq, $frame[5])
        Case "none"
            Return SetError(9, $seq, "")
        Case "alt"
            Return SetError(10, $seq, "")
        Case "limit"
            Return SetError(11, $seq, "")
    EndSwitch
    Return SetError(12, $seq, "")
EndFunc

; Waits for the command after number $after, see _Shiba_TerminalRead, and returns its output.
Func _Shiba_WaitOutput($session, $pane, $after, ByRef $status, $timeout = 5000)
    $status = "?"
    If Not IsInt($after) Or $after < 0 Then Return SetError(2, 0, "")
    Local $timer = TimerInit(), $reply, $err, $seq
    Do
        $reply = _Shiba_LastOutput($session, $pane, $status)
        $err = @error
        $seq = @extended
        If Not $err And $seq > $after Then
            If $seq > $after + 1 Then
                $status = "?"
                Return SetError(13, $seq, "")
            EndIf
            Return SetExtended($seq, $reply)
        EndIf
        If $err And $err <> 7 And $err <> 9 And $err <> 10 And Not ($err >= 11 And $seq <= $after) Then Return SetError($err, $seq, "")
        Sleep(100)
    Until TimerDiff($timer) >= $timeout
    $status = "?"
    Return SetError(4, $err, "")
EndFunc

Func __ShibaPane($iSession, $iPane)
    If Not StringRegExp(String($iSession), "^\d+$") Or Not StringRegExp(String($iPane), "^\d+$") Then Return SetError(2, 0, "")
    Return "session." & $iSession & ".terminal." & $iPane & "."
EndFunc

; Allows or forbids reading this pane. It counts for every program of this computer that can
; read windows, so switch it off again when the script is done.
Func _Shiba_TerminalShare($iSession, $iPane, $bOn = True)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Then Return SetError(2, 0, False)
    If Not _Shiba_Press($base & "menu") Or Not _Shiba_WaitDescribed($base & "menu.read_screen") Then Return SetError(@error, 0, False)
    Sleep(150)
    Local $err = 0, $changed = _Shiba_IsChecked($base & "menu.read_screen") <> ($bOn = True)
    ; A protected server lets nobody read its terminal, and a script cannot change that.
    If $changed And Not _Shiba_IsEnabled($base & "menu.read_screen") Then $err = 17
    If $err Then $changed = False
    If $changed Then
        If Not _Shiba_Click($base & "menu.read_screen") Then $err = @error
    EndIf
    If Not $changed Or $err Or _Shiba_IsAvailable($base & "menu.read_screen") Then _Shiba_Key("{ESC}")
    _Shiba_WaitGone($base & "menu.read_screen", 1500)
    If $err Then Return SetError($err, 0, False)
    ; Until the pane really gives its text or does not any more.
    Local $timer = TimerInit()
    Do
        _Shiba_TerminalRead($iSession, $iPane)
        $err = @error
        If $err = ($bOn ? 0 : 8) Then Return True
        Sleep(60)
    Until TimerDiff($timer) >= 2500
    Return SetError($bOn ? $err : 4, 0, False)
EndFunc

; Runs one command, waits for its end and returns what it printed; $sStatus is the exit code.
; The shell must mark its commands (OSC 133) or be named: $sShell = "sh" or "powershell".
; Then the command gets two short lines around it that show where the answer begins and ends;
; @extended is 1 when the beginning of a long answer is no longer on screen.
; @error 15: the program asks about the command (_Shiba_Question), a person decides.
; Reading is allowed only while the command runs. For many commands call _Shiba_TerminalShare
; before the first one: then it stays allowed, and each of them is faster.
Func _Shiba_TerminalRun($iSession, $iPane, $sCommand, ByRef $sStatus, $iTimeout = 30000, $sShell = "")
    $sStatus = "?"
    If $sCommand = "" Or StringRegExp($sCommand, "[[:cntrl:]]") Or Not StringRegExp($sShell, "^(sh|powershell)?$") Then Return SetError(2, 0, "")
    If Not _Shiba_Activate() Then Return SetError(@error, 0, "")
    _Shiba_TerminalRead($iSession, $iPane)
    Local $private = @error = 8
    If @error And Not $private Then Return SetError(@error, @extended, "")
    If $private And Not _Shiba_TerminalShare($iSession, $iPane) Then Return SetError(@error, 0, "")
    Local $answer = __ShibaRunCommand($iSession, $iPane, $sCommand, $sStatus, $iTimeout, $sShell), $failed = @error, $more = @extended
    ; Behind a question the menu cannot be reached: then the switch stays on.
    If $private And $failed <> 15 And Not _Shiba_TerminalShare($iSession, $iPane, False) And Not $failed Then Return SetError(@error, 0, $answer)
    Return SetError($failed, $more, $answer)
EndFunc

Func __ShibaRunCommand($iSession, $iPane, $sCommand, ByRef $sStatus, $iTimeout, $sShell)
    _Shiba_TerminalRead($iSession, $iPane)
    Local $before = @extended, $timer = TimerInit(), $reply, $err, $extra
    If $sShell = "" Then
        If Not _Shiba_TerminalType($iSession, $iPane, $sCommand, True) Then Return SetError(@error, 0, "")
        Do
            $reply = _Shiba_WaitOutput($iSession, $iPane, $before, $sStatus, 400)
            $err = @error
            $extra = @extended
            If $err <> 4 Then Return SetError($err, $extra, $reply)
            If __ShibaAsksAboutCommand() Then Return SetError(15, 0, "")
        Until TimerDiff($timer) >= $iTimeout
        Return SetError(4, 0, "")
    EndIf
    Local $id = Random(100000, 999999, 1), $line
    ; The typed line never holds the marks themselves, only the printed one does.
    If $sShell = "sh" Then
        $line = "printf '%s%s\n' shiba- " & $id & "; " & $sCommand & "; printf '\n%s%s=%s\n' shiba- " & $id & " $?"
    Else
        $line = "'shiba-'+'" & $id & "'; " & $sCommand & "; ""`nshiba-""+'" & $id & "='+[int](-not $?)"
    EndIf
    If Not _Shiba_TerminalType($iSession, $iPane, $line, True) Then Return SetError(@error, 0, "")
    Local $screen, $end, $start
    Do
        Sleep(100)
        $screen = _Shiba_TerminalRead($iSession, $iPane)
        $err = @error
        If $err And $err <> 7 Then Return SetError($err, 0, "")
        $end = StringRegExp($screen, "(?m)^shiba-" & $id & "=(\d+)\s*$", 1)
        If IsArray($end) Then
            $sStatus = Number($end[0])
            $reply = StringLeft($screen, StringInStr($screen, "shiba-" & $id & "=", 1) - 1)
            $start = StringInStr($reply, "shiba-" & $id, 1)
            If $start Then $reply = StringTrimLeft($reply, $start + StringLen("shiba-" & $id) - 1)
            Return SetExtended($start ? 0 : 1, StringRegExpReplace($reply, "^\r?\n|\s+$", ""))
        EndIf
        If __ShibaAsksAboutCommand() Then Return SetError(15, 0, "")
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

Func __ShibaAsksAboutCommand()
    Local $what = _Shiba_Question()
    Return $what = "command" Or $what = "way_back" Or $what = "agent"
EndFunc

; One entry of the menu ... of a pane: search, split_right, split_down, fontsmaller, fontlarger,
; broadcast, terminalsettings, clear, reconnect, closechannel.
Func _Shiba_TerminalMenu($iSession, $iPane, $sEntry)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Or Not StringRegExp($sEntry, "^[a-z_]+$") Then Return SetError(2, 0, False)
    Local $ok = _Shiba_Menu($base & "menu", $base & "menu." & $sEntry)
    Return SetError(@error, 0, $ok)
EndFunc

; One entry of the menu of the right button: paste, selectall, copylastoutput, previousprompt,
; nextprompt, fileshere, findeverywhere, quietoutput, preparecommands, clearscrollback, palette.
Func _Shiba_TerminalContext($iSession, $iPane, $sEntry)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Or Not StringRegExp($sEntry, "^[a-z_]+$") Then Return SetError(2, 0, False)
    Local $ok = _Shiba_ContextMenu($base & "surface", $base & "context." & $sEntry)
    Return SetError(@error, 0, $ok)
EndFunc

; Splits a pane and returns the number of the new one. $sSide is right or down.
Func _Shiba_TerminalSplit($iSession, $iPane, $sSide = "right", $iTimeout = 15000)
    Local $base = __ShibaPane($iSession, $iPane), $known = "|", $list
    If @error Or Not StringRegExp($sSide, "^(right|down)$") Then Return SetError(2, 0, "")
    $list = _Shiba_TerminalList()
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $list[0][0]
        $known &= $list[$i][0] & "." & $list[$i][1] & "|"
    Next
    If Not _Shiba_Press($base & "split_" & $sSide) Then Return SetError(@error, 0, "")
    Local $timer = TimerInit()
    Do
        Sleep(100)
        $list = _Shiba_TerminalList()
        If @error Then ContinueLoop
        For $i = 1 To $list[0][0]
            If Not StringInStr($known, "|" & $list[$i][0] & "." & $list[$i][1] & "|") Then Return $list[$i][1]
        Next
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; Ends the shell of one pane; the last one goes with its tab. @error 15: the program asks.
Func _Shiba_TerminalClose($iSession, $iPane, $iTimeout = 5000)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Then Return SetError(2, 0, False)
    ; The only pane has no button of its own: its tab is closed.
    If Not _Shiba_IsAvailable($base & "close") And _Shiba_IsAvailable($base & "menu") Then
        Local $closed = _Shiba_WindowClose($iSession, $iTimeout)
        Return SetError(@error, 0, $closed)
    EndIf
    If Not _Shiba_Press($base & "close") Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(80)
        If _Shiba_Question() <> "" Then Return SetError(15, 0, False)
        If Not _Shiba_IsAvailable($base & "surface") Then Return True
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Searches in one pane; the search stays open. $sGo: next, previous or "" only to mark them.
Func _Shiba_TerminalFind($iSession, $iPane, $sText, $sGo = "")
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Or $sText = "" Or Not StringRegExp($sGo, "^(next|previous)?$") Then Return SetError(2, 0, False)
    If Not _Shiba_IsAvailable($base & "find.query") Then
        If Not _Shiba_Press($base & "find") Or Not _Shiba_WaitElement($base & "find.query") Then Return SetError(@error, 0, False)
    EndIf
    If Not _Shiba_Fill($base & "find.query", $sText) Then Return SetError(@error, 0, False)
    ; Its buttons wake up when there is something to go to, and fall asleep when there is not.
    Sleep(250)
    If Not _Shiba_WaitElement($base & "find.next", 1500) Then Return SetError(3, 0, False)
    If $sGo <> "" And Not _Shiba_Press($base & "find." & $sGo) Then Return SetError(@error, 0, False)
    Return True
EndFunc

Func _Shiba_TerminalFindClose($iSession, $iPane)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Then Return SetError(2, 0, False)
    If Not _Shiba_Press($base & "find.close") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone($base & "find.query")
    Return SetError(@error, 0, $ok)
EndFunc

; One key for a pane, such as "{UP}" or "^{ENTER}"; "^c" stops a program, "^d" ends the input.
Func _Shiba_TerminalKey($iSession, $iPane, $sKey)
    If Not StringRegExp($sKey, "^\^[a-z]$|^[\^+]{0,2}\{(ENTER|ESC|TAB|SPACE|UP|DOWN|LEFT|RIGHT|HOME|END|PGUP|PGDN|DEL|BS|F([1-9]|1[0-2]))\}$") Then Return SetError(2, 0, False)
    ; Typing nothing gives this pane the focus and proves it.
    If Not _Shiba_Activate() Or Not _Shiba_TerminalType($iSession, $iPane, "") Then Return SetError(@error, 0, False)
    Send($sKey)
    Return True
EndFunc

; Types a saved snippet into the shell, chosen by its name; $bRun runs it at once.
; @error 3: no such snippet. @error 15: the program asks whether to run it.
Func _Shiba_TerminalSnippet($iSession, $iPane, $sName, $bRun = False)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Or $sName = "" Then Return SetError(2, 0, False)
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    If Not _Shiba_RightClick($base & "surface") Then Return SetError(@error, 0, False)
    Local $err = 0, $path = __ShibaEnding("menu\.pointer_actions\." & ($bRun ? "run_snippet" : "snippets"), "", 2500)
    If @error Then $err = 3
    If Not $err And Not _Shiba_Press($path, 1000) Then $err = @error
    If Not $err Then
        $path = __ShibaEnding("snippet\." & ($bRun ? "run" : "insert") & "\.[0-9a-f]+", $sName, 1500)
        If @error Then $err = 3
        If Not $err And Not _Shiba_Press($path, 1000) Then $err = @error
    EndIf
    If $err Then
        _Shiba_Key("{ESC}")
        _Shiba_Key("{ESC}")
        Sleep(200)
        Return SetError($err, 0, False)
    EndIf
    _Shiba_WaitGone($path, 1000)
    If _Shiba_Question() <> "" Then Return SetError(15, 0, False)
    Return True
EndFunc

; The control whose path ends like this, with this name if one is given.
Func __ShibaEnding($sPattern, $sName, $iTimeout)
    Local $timer = TimerInit(), $rows
    Do
        $rows = _Shiba_Elements()
        If Not @error Then
            For $i = 1 To $rows[0][0]
                If StringRegExp($rows[$i][0], "(^|\.)" & $sPattern & "$") And ($sName = "" Or $rows[$i][1] == $sName) Then Return $rows[$i][0]
            Next
        EndIf
        Sleep(60)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; Runs a command of the palette in a pane, named as in palette.command.*: search, splitright,
; copylastoutput and so on. @error 16: it cannot be used now.
Func _Shiba_TerminalPalette($iSession, $iPane, $sCommand)
    Local $base = __ShibaPane($iSession, $iPane)
    If @error Or Not StringRegExp($sCommand, "^[a-z]+$") Then Return SetError(2, 0, False)
    If Not _Shiba_TerminalContext($iSession, $iPane, "palette") Then Return SetError(@error, 0, False)
    Local $query = __ShibaEnding("command_palette\.query", "", 3000), $err = @error
    Local $path = $err ? "" : __ShibaEnding("palette\.command\." & $sCommand, "", 1500)
    If Not $err And @error Then $err = 3
    If Not $err And Not _Shiba_Press($path, 2000) Then $err = @error
    If $err Then
        _Shiba_Key("{ESC}")
        If $query <> "" Then _Shiba_WaitGone($query, 1000)
        Return SetError($err, 0, False)
    EndIf
    _Shiba_WaitGone($query, 2000)
    Return True
EndFunc
