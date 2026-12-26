#include-once
; The tabs of a profile besides Login: Options, Terminal, SSH, Tunnels, Files, Unlock, Notes.
#include "Action.au3"

Func _Shiba_TabSelect($sTab)
    If Not StringRegExp($sTab, "^(login|options|terminal|ssh|tunnels|files|unlock|notes)$") Then Return SetError(2, 0, False)
    ; The page is there only when the program marks its tab. A question may keep it away.
    Local $ok = _Shiba_SetChecked("tabs." & $sTab, True)
    Return SetError(@error, @extended, $ok)
EndFunc

; Back from a terminal or files to the pages of the profile.
Func _Shiba_EditorShow()
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    If _Shiba_IsAvailable("tabs.login") Then Return True
    If @error = 1 Then Return SetError(1, 0, False)
    ; With many tabs the first one is out of sight.
    If _Shiba_IsAvailable("workspace.editor") Or _Shiba_ScrollTo("workspace.tabs_bar", "workspace.editor", 3, 60, True) Then _Shiba_Click("workspace.editor")
    Local $h = _Shiba_WaitElement("tabs.login")
    Return SetError(@error, 0, $h <> 0)
EndFunc

; The tab a setting of a profile is on, by its path.
Func __ShibaTabOf($sPath)
    Local Static $tabs[8][2] = [["^login\.", "login"], ["^options(_tab)?\.", "options"], ["^terminal\.|^highlight\.|^output_highlight\.", "terminal"], ["^ssh(_tab)?\.", "ssh"], _
        ["^(tunnels|forward|forward_tabs)\.", "tunnels"], ["^(files|sftp_tab|drive)\.", "files"], ["^unlock(_tab)?\.", "unlock"], ["^notes_tab\.", "notes"]]
    For $i = 0 To UBound($tabs) - 1
        If StringRegExp($sPath, $tabs[$i][0]) Then Return $tabs[$i][1]
    Next
    Return SetError(2, 0, "")
EndFunc

; One setting of the open profile, on whatever tab it is:
; _Shiba_OptionSet("terminal.protocol", "xterm"), _Shiba_OptionSet("options.reconnect", True).
; _Shiba_ProfileSave keeps it.
Func _Shiba_OptionSet($sPath, $vValue)
    Local $tab = __ShibaTabOf($sPath)
    If @error Then Return SetError(2, 0, False)
    If Not _Shiba_EditorShow() Or Not _Shiba_TabSelect($tab) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill($sPath, $vValue)
    Return SetError(@error, @extended, $ok)
EndFunc

; True or False for a box, otherwise the text, number or choice.
Func _Shiba_OptionGet($sPath)
    Local $tab = __ShibaTabOf($sPath)
    If @error Then Return SetError(2, 0, "")
    If Not _Shiba_EditorShow() Or Not _Shiba_TabSelect($tab) Or Not _Shiba_WaitDescribed($sPath) Then Return SetError(@error, 0, "")
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, "")
    If $info[2] = "password" Then Return SetError(6, 0, "")
    If $info[2] = "check" Or $info[2] = "radio" Then Return $info[4] = "on"
    Return $info[5]
EndFunc

; The page with notes, several lines.
Func _Shiba_NotesSet($sText)
    Local $ok = _Shiba_OptionSet("notes_tab.notes", $sText)
    Return SetError(@error, @extended, $ok)
EndFunc

Func _Shiba_NotesGet()
    Local $text = _Shiba_OptionGet("notes_tab.notes")
    Return SetError(@error, @extended, $text)
EndFunc

; Width and height of a new terminal, in characters.
Func _Shiba_TerminalSize($iColumns, $iRows)
    If Not _Shiba_EditorShow() Or Not _Shiba_TabSelect("terminal") Then Return SetError(@error, 0, False)
    If Not _Shiba_Press("terminal.dimensions") Or Not _Shiba_WaitElement("terminal.dimensions.columns") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill("terminal.dimensions.columns", $iColumns) And _Shiba_Fill("terminal.dimensions.rows", $iRows), $err = @error
    If Not _Shiba_Press("terminal.dimensions.close") Then Return SetError(@error, 0, False)
    _Shiba_WaitGone("terminal.dimensions.close")
    Return SetError($ok ? 0 : $err, 0, $ok)
EndFunc

; Rules of the Tunnels tab. $sSide is local (client to server) or remote (server to client).
; [0][0] = count, [n][0] = path, [n][1] = the row as text.
Func _Shiba_TunnelList($sSide = "local")
    If Not __ShibaTunnels($sSide) Then Return SetError(@error, 0, 0)
    Local $rows = _Shiba_Elements("tunnels.rule.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[$rows[0][0] + 1][2]
    $list[0][0] = $rows[0][0]
    For $i = 1 To $rows[0][0]
        $list[$i][0] = $rows[$i][0]
        $list[$i][1] = $rows[$i][1]
    Next
    Return $list
EndFunc

Func __ShibaTunnels($sSide)
    If Not StringRegExp($sSide, "^(local|remote)$") Then Return SetError(2, 0, False)
    If Not _Shiba_EditorShow() Or Not _Shiba_TabSelect("tunnels") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill("tunnels." & $sSide, True)
    Return SetError(@error, @extended, $ok)
EndFunc

; Adds a rule: _Shiba_TunnelAdd("local", 8080, "127.0.0.1:80"). It is saved with the profile.
; @error 6: the program does not accept the values, and nothing is added.
Func _Shiba_TunnelAdd($sSide, $iPort, $sTarget, $sAddress = "127.0.0.1", $sComment = "")
    Local $before = _Shiba_TunnelList($sSide)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Press("forward_tabs.add") Or Not _Shiba_WaitElement("forward_tabs.bind_port") Then Return SetError(@error, 0, False)
    Local $fields[4][2] = [["forward_tabs.bind_address", $sAddress], ["forward_tabs.bind_port", $iPort], ["forward_tabs.target", $sTarget], ["forward_tabs.comment", $sComment]]
    Local $err = 0
    If Not _Shiba_FillForm($fields) Then $err = @error
    If Not $err And Not _Shiba_Press("forward.ok") Then $err = @error
    If Not $err And Not _Shiba_WaitGone("forward_tabs.bind_port", 1200) Then $err = 6
    If $err Then
        _Shiba_Press("forward_tabs.cancel", 1000)
        _Shiba_WaitGone("forward_tabs.cancel", 1500)
        Return SetError($err, 0, False)
    EndIf
    Local $now = _Shiba_TunnelList($sSide)
    If @error Or $now[0][0] <> $before[0][0] + 1 Then Return SetError(4, 0, False)
    Return True
EndFunc

; Takes away the rule that listens on this port.
Func _Shiba_TunnelRemove($sSide, $iPort)
    Local $list = _Shiba_TunnelList($sSide), $path = ""
    If @error Then Return SetError(@error, 0, False)
    For $i = 1 To $list[0][0]
        If Not StringRegExp($list[$i][1], "(^|[\s:])" & Int($iPort) & "(\s|$)") Then ContinueLoop
        If $path <> "" Then Return SetError(3, 1, False)
        $path = $list[$i][0]
    Next
    If $path = "" Then Return SetError(3, 0, False)
    If Not _Shiba_Press($path) Or Not _Shiba_Press("forward_tabs.remove") Then Return SetError(@error, 0, False)
    Local $timer = TimerInit(), $now
    Do
        Sleep(80)
        $now = _Shiba_TunnelList($sSide)
        If Not @error And $now[0][0] = $list[0][0] - 1 Then Return True
    Until TimerDiff($timer) >= 3000
    Return SetError(4, 0, False)
EndFunc
