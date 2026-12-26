#include-once
; The Login tab: address, SSH, the other services of the server, and connecting.
#include "Profiles.au3"
#include "Editor.au3"
#include "Terminal.au3"
#include "Workspace.au3"

; One field of the login page: address, name, user, port, auth, kbdi_fallback, store_password.
; What is folded away is unfolded first. Passwords are typed by a person.
Func _Shiba_LoginSet($sField, $vValue)
    Local $path = __ShibaLoginField($sField)
    If @error Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill($path, $vValue)
    Return SetError(@error, @extended, $ok)
EndFunc

Func _Shiba_LoginGet($sField)
    Local $path = __ShibaLoginField($sField)
    If @error Then Return SetError(@error, 0, "")
    Local $value = _Shiba_GetValue($path)
    Return SetError(@error, @extended, $value)
EndFunc

Func __ShibaLoginField($sField)
    If Not StringRegExp($sField, "^[a-z][a-z0-9_]*$") Then Return SetError(2, 0, "")
    If Not _Shiba_TabSelect("login") Then Return SetError(@error, 0, "")
    If $sField = "address" Or $sField = "name" Then Return "login." & $sField
    Local $path = "login.ssh." & $sField
    If Not _Shiba_WaitDescribed($path, 300) Then
        If Not _Shiba_Fill("login.ssh.settings", True) Then Return SetError(@error, 0, "")
        If Not _Shiba_WaitDescribed($path, 2000) Then Return SetError(3, 0, "")
    EndIf
    Return $path
EndFunc

; The services of the chosen profile: [0][0] = count, [n][0] = kind, [n][1] = path to put
; before .user, .open, .remove and so on. The second one of a kind has a number in its path.
Func _Shiba_ServiceList()
    If Not _Shiba_TabSelect("login") Then Return SetError(@error, 0, 0)
    Local $rows = _Shiba_Elements("login."), $list[1][2] = [[0, ""]], $match
    If @error Then Return SetError(@error, @extended, 0)
    For $i = 1 To $rows[0][0]
        $match = StringRegExp($rows[$i][0], "^(login\.(?:service\.\d+\.)?([a-z0-9]+))\.remove$", 1)
        If Not IsArray($match) Then ContinueLoop
        $list[0][0] += 1
        ReDim $list[$list[0][0] + 1][2]
        $list[$list[0][0]][0] = $match[1]
        $list[$list[0][0]][1] = $match[0]
    Next
    Return $list
EndFunc

; The path of the $n-th service of a kind.
Func _Shiba_ServiceFind($sKind, $n = 1)
    If Not StringRegExp($sKind, "^(ssh|rdp|vnc|ftps|webdav|smb|s3|winrm|telnet|serial)$") Then Return SetError(2, 0, "")
    Local $list = _Shiba_ServiceList(), $seen = 0
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $list[0][0]
        If $list[$i][0] = $sKind Then $seen += 1
        If $seen = $n Then Return $list[$i][1]
    Next
    Return SetError(3, 0, "")
EndFunc

; Adds a service to the open profile and returns its path. It is saved with the profile.
Func _Shiba_ServiceAdd($sKind)
    If Not StringRegExp($sKind, "^(ssh|rdp|vnc|ftps|webdav|smb|s3|winrm|telnet|serial)$") Then Return SetError(2, 0, "")
    Local $before = _Shiba_ServiceList()
    If @error Then Return SetError(@error, 0, "")
    If Not _Shiba_Press("login.add." & $sKind) Then Return SetError(@error, 0, "")
    Local $timer = TimerInit(), $now, $known = "|"
    For $i = 1 To $before[0][0]
        $known &= $before[$i][1] & "|"
    Next
    Do
        Sleep(120)
        $now = _Shiba_ServiceList()
        If @error Then ContinueLoop
        For $i = 1 To $now[0][0]
            If $now[$i][0] = $sKind And Not StringInStr($known, "|" & $now[$i][1] & "|", 1) Then Return $now[$i][1]
        Next
    Until TimerDiff($timer) >= 4000
    Return SetError(4, 0, "")
EndFunc

; One field of a service: user, address, domain, share, workgroup, https, through_ssh, path, settings
; (serial), more. The settings of the service are unfolded when needed.
Func _Shiba_ServiceSet($sKind, $sField, $vValue, $n = 1)
    Local $path = __ShibaServiceField($sKind, $sField, $n)
    If @error Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill($path, $vValue)
    Return SetError(@error, @extended, $ok)
EndFunc

Func _Shiba_ServiceGet($sKind, $sField, $n = 1)
    Local $path = __ShibaServiceField($sKind, $sField, $n)
    If @error Then Return SetError(@error, 0, "")
    Local $info = _Shiba_Element($path)
    If @error Then Return SetError(@error, @extended, "")
    If $info[2] = "password" Then Return SetError(6, 0, "")
    If $info[2] = "check" Then Return $info[4] = "on"
    Return $info[5]
EndFunc

Func __ShibaServiceField($sKind, $sField, $n)
    If Not StringRegExp($sField, "^[a-z][a-z0-9_]*$") Then Return SetError(2, 0, "")
    Local $base = _Shiba_ServiceFind($sKind, $n), $tail = "." & $sField, $rows
    If @error Then Return SetError(@error, 0, "")
    If $sField = "through_ssh" Then $tail = ".through"
    For $try = 1 To 2
        $rows = _Shiba_Elements($base & ".")
        If @error Then Return SetError(@error, @extended, "")
        For $i = 1 To $rows[0][0]
            ; "settings" of a serial port is a field, of the others a button.
            If $sField = "settings" And $rows[$i][0] = $base & ".settings" Then ContinueLoop
            If StringRight($rows[$i][0], StringLen($tail)) == $tail Then Return $rows[$i][0]
        Next
        If $try = 1 And Not _Shiba_Fill($base & ".settings", True) Then Return SetError(@error, 0, "")
        Sleep(200)
    Next
    Return SetError(3, 0, "")
EndFunc

Func _Shiba_ServiceRemove($sKind, $n = 1)
    Local $base = _Shiba_ServiceFind($sKind, $n)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Press($base & ".remove") Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(80)
        __ShibaElement($base & ".remove", 0)
        If @error = 3 Then Return True
    Until TimerDiff($timer) >= 3000
    Return SetError(4, 0, False)
EndFunc

; Opens a service of a saved profile and returns the number of its tab (_Shiba_TabList).
; @error 15: the program asks something, @extended as in _Shiba_Connect.
Func _Shiba_ServiceOpen($sName, $sKind, $iTimeout = 30000, $n = 1)
    If Not _Shiba_ProfileSelect($sName) Then Return SetError(@error, @extended, "")
    Local $base = _Shiba_ServiceFind($sKind, $n)
    If @error Then Return SetError(@error, 0, "")
    Local $tab = __ShibaOpenTab($base & ($sKind = "ssh" ? ".open_terminal" : ".open"), $iTimeout)
    Return SetError(@error, @extended, $tab)
EndFunc

; Presses a button and waits for the tab it opens.
Func __ShibaOpenTab($sButton, $iTimeout)
    Local $before = _Shiba_TabList(), $known = "|", $now, $ask
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $before[0][0]
        $known &= $before[$i][0] & "|"
    Next
    If Not _Shiba_Press($sButton) Then Return SetError(@error, 0, "")
    Local $timer = TimerInit()
    Do
        Sleep(150)
        $ask = __ShibaLoginQuestion()
        If $ask Then Return SetError(15, $ask, "")
        $now = _Shiba_TabList()
        If @error Then ContinueLoop
        For $i = 1 To $now[0][0]
            If Not StringInStr($known, "|" & $now[$i][0] & "|", 1) Then Return $now[$i][0]
        Next
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; 1 unknown host key, 2 password or a code, 3 passphrase of a key, 4 the host key has changed.
Func __ShibaLoginQuestion()
    If _Shiba_IsAvailable("host_key.cancel") Then Return 1
    If _Shiba_IsAvailable("auth.cancel") Then Return 2
    If _Shiba_IsAvailable("key_login.cancel") Then Return 3
    If _Shiba_IsAvailable("dialog.host_key_dialog.cancel") Then Return 4
    Return 0
EndFunc

; The SHA-256 fingerprint in the question about an unknown server, "" when nothing is asked.
Func _Shiba_HostKeyShown()
    If Not _Shiba_IsAvailable("host_key.cancel") Then Return SetError(@error = 3 ? 0 : @error, 0, "")
    Local $text = _Shiba_GetName("host_key.sha256")
    Return SetError(@error, @extended, $text)
EndFunc

; Accepts an unknown server only when its key is the one the script already knows, for
; example from the administrator. Anything else is refused: @error 6, and the question stays.
Func _Shiba_HostKeyAccept($sSha256, $bSave = True)
    Local $shown = _Shiba_HostKeyShown()
    If @error Then Return SetError(@error, 0, False)
    If $shown = "" Then Return SetError(3, 0, False)
    If StringLen($sSha256) < 40 Or Not (StringRegExpReplace($shown, "^SHA256:|=+$", "") == StringRegExpReplace($sSha256, "^SHA256:|=+$", "")) Then Return SetError(6, 0, False)
    If Not _Shiba_Press($bSave ? "host_key.save" : "host_key.once") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone("host_key.cancel")
    Return SetError(@error, 0, $ok)
EndFunc

; Closes the greeting of the server if it is there and returns its text.
Func _Shiba_BannerClose($iTimeout = 0)
    If Not _Shiba_WaitElement("banner.ok", $iTimeout) Then Return SetError(@error = 4 ? 0 : @error, 0, "")
    Local $text = _Shiba_GetName("banner.text")
    If Not _Shiba_Press("banner.ok") Then Return SetError(@error, 0, $text)
    _Shiba_WaitGone("banner.ok")
    Return $text
EndFunc

; Opens a terminal of a saved profile and waits for its pane: [0] = session, [1] = pane.
; Questions stay on screen for a person: then @error is 15 and @extended is 1 for an unknown
; host key, 2 for a password, 3 for the passphrase of a key, 4 for a changed host key.
Func _Shiba_Connect($sName, $iTimeout = 30000)
    Local $before = _Shiba_TerminalList()
    If @error Then Return SetError(@error, 0, 0)
    If Not _Shiba_ProfileSelect($sName) Then Return SetError(@error, @extended, 0)
    If Not _Shiba_Press("login.ssh.open_terminal") Then Return SetError(@error, 0, 0)
    Local $pane = _Shiba_WaitTerminal($before, $iTimeout)
    Return SetError(@error, @extended, $pane)
EndFunc

; Waits for a pane that is not in $aBefore, the result of _Shiba_TerminalList. Also useful
; after a person has answered a question of _Shiba_Connect.
Func _Shiba_WaitTerminal(Const ByRef $aBefore, $iTimeout = 30000)
    Local $timer = TimerInit(), $now, $known, $ask
    Do
        Sleep(120)
        $ask = __ShibaLoginQuestion()
        If $ask Then Return SetError(15, $ask, 0)
        _Shiba_BannerClose()
        $now = _Shiba_TerminalList()
        If @error Then ContinueLoop
        For $i = 1 To $now[0][0]
            $known = False
            For $j = 1 To $aBefore[0][0]
                If $now[$i][0] == $aBefore[$j][0] And $now[$i][1] == $aBefore[$j][1] Then $known = True
            Next
            If $known Then ContinueLoop
            Local $pane[2] = [$now[$i][0], $now[$i][1]]
            Return $pane
        Next
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, 0)
EndFunc

; Ends the connection of the chosen profile. @error 15: the program asks first.
Func _Shiba_Disconnect($sName)
    If Not _Shiba_ProfileSelect($sName) Then Return SetError(@error, @extended, False)
    If Not _Shiba_Press("login.ssh.log_out") Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(100)
        If _Shiba_Question() = "logout" Then Return SetError(15, 0, False)
        If Not _Shiba_IsAvailable("login.ssh.log_out") Then Return True
    Until TimerDiff($timer) >= 8000
    Return SetError(4, 0, False)
EndFunc
