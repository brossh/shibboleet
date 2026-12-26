#include-once
; Client keys and the keys of known servers. Passphrases are typed by a person.
#include "Login.au3"

; Opens the window with client keys from the SSH settings of the open profile.
Func _Shiba_KeysOpen()
    Local $ok = __ShibaKeyWindow("login.ssh.keys", "keys_ui.close")
    Return SetError(@error, 0, $ok)
EndFunc

Func __ShibaKeyWindow($sButton, $sClose)
    If _Shiba_IsAvailable($sClose) Then Return True
    If Not _Shiba_EditorShow() Or Not _Shiba_TabSelect("login") Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("login.ssh.settings", True) Or Not _Shiba_WaitDescribed($sButton) Then Return SetError(@error, 0, False)
    If Not _Shiba_Press($sButton) Or Not _Shiba_WaitElement($sClose) Then Return SetError(@error, 0, False)
    Sleep(150)
    Return True
EndFunc

Func _Shiba_KeysClose()
    Local $path = _Shiba_IsAvailable("host_keys_ui.close") ? "host_keys_ui.close" : "keys_ui.close"
    If Not _Shiba_Press($path) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone($path)
    Return SetError(@error, 0, $ok)
EndFunc

; [0][0] = count, [n][0] = path, [n][1] = name, [n][2] = name with the fingerprint.
Func _Shiba_KeyList()
    If Not _Shiba_KeysOpen() Then Return SetError(@error, 0, 0)
    Local $list = __ShibaKeyRows("keys.item.")
    Return SetError(@error, @extended, $list)
EndFunc

Func __ShibaKeyRows($sPrefix)
    Local $rows = _Shiba_Elements($sPrefix)
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[$rows[0][0] + 1][3]
    $list[0][0] = $rows[0][0]
    For $i = 1 To $rows[0][0]
        $list[$i][0] = $rows[$i][0]
        $list[$i][1] = $rows[$i][5]
        $list[$i][2] = $rows[$i][1]
    Next
    Return $list
EndFunc

; Chooses a key by its name.
Func _Shiba_KeySelect($sName)
    If Not _Shiba_KeysOpen() Then Return SetError(@error, 0, False)
    Local $path = _Shiba_Find("keys.item.", $sName)
    If @error Then Return SetError(@error, @extended, False)
    ; A second click on a chosen row would open it.
    If _Shiba_IsChecked($path) Then Return True
    Local $ok = _Shiba_SetChecked($path, True)
    Return SetError(@error, 0, $ok)
EndFunc

; What the window says about a key: [0] = comment, [1] = SHA-256, [2] = MD5.
Func _Shiba_KeyInfo($sName)
    If Not _Shiba_KeySelect($sName) Then Return SetError(@error, @extended, 0)
    Sleep(150)
    Local $info[3] = [_Shiba_GetName("keys_ui.fact.comment"), _Shiba_GetName("keys_ui.fact.sha256"), _Shiba_GetName("keys_ui.fact.md5")]
    If @error Then Return SetError(@error, @extended, 0)
    Return $info
EndFunc

; Makes a key without a passphrase of its own; the vault keeps it encrypted. $sKind is rsa,
; ecdsa, ed25519 or mldsa. Returns the name of the new key.
Func _Shiba_KeyGenerate($sKind = "ed25519", $sComment = "", $iTimeout = 60000)
    Local $kinds = StringSplit("rsa ecdsa ed25519 mldsa", " ", 2), $number = -1
    For $i = 0 To 3
        If $kinds[$i] = $sKind Then $number = $i
    Next
    If $number < 0 Then Return SetError(2, 0, "")
    Local $before = _Shiba_KeyList(), $known = "|", $now
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $before[0][0]
        $known &= $before[$i][0] & "|"
    Next
    If Not _Shiba_Press("keys_ui.buttons.generate_key") Or Not _Shiba_WaitElement("keys.algorithm") Then Return SetError(@error, 0, "")
    Sleep(150)
    Local $err = 0
    If Not _Shiba_Fill("keys.algorithm", $number) Then $err = @error
    If Not $err And $sComment <> "" And Not _Shiba_Fill("keys.generate.comment", $sComment) Then $err = @error
    If Not $err And Not _Shiba_Press("keys_ui.dialog_ui.generate") Then $err = @error
    If $err Then
        _Shiba_Press("keys.generate.cancel", 500)
        Return SetError($err, 0, "")
    EndIf
    Local $timer = TimerInit()
    Do
        Sleep(200)
        $now = __ShibaKeyRows("keys.item.")
        If @error Then ContinueLoop
        For $i = 1 To $now[0][0]
            If StringInStr($known, "|" & $now[$i][0] & "|", 1) Then ContinueLoop
            ; The dialog that fades away would take the next click.
            _Shiba_WaitGone("keys.generate.cancel")
            Return $now[$i][1]
        Next
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; Writes the public half of a key to a new file. $sFormat is openssh or ssh2.
Func _Shiba_KeyExportPublic($sName, $sFile, $sFormat = "openssh")
    If FileExists($sFile) Or Not StringRegExp($sFormat, "^(openssh|ssh2)$") Then Return SetError(2, 0, False)
    If Not _Shiba_KeySelect($sName) Then Return SetError(@error, @extended, False)
    Local $err = 0, $timer
    If Not _Shiba_Press("keys_ui.buttons.export") Or Not _Shiba_WaitElement("keys.export.public") Then Return SetError(@error, 0, False)
    Sleep(150)
    If Not _Shiba_Fill("keys.export.public", True) Or Not _Shiba_Fill("keys.export." & $sFormat, True) Or Not _Shiba_Press("keys_ui.dialog_ui.export") Then
        $err = @error
        _Shiba_Press("keys.export.cancel", 500)
        Return SetError($err, 0, False)
    EndIf
    If Not _Shiba_WaitElement("keys.save.path") Then Return SetError(@error, 0, False)
    Sleep(150)
    If Not _Shiba_Fill("keys.save.path", $sFile) Or Not _Shiba_Press("keys.save.submit") Then $err = @error
    $timer = TimerInit()
    While Not $err And Not FileExists($sFile)
        If TimerDiff($timer) > 3000 Then $err = 4
        Sleep(50)
    WEnd
    If $err Then _Shiba_Press("keys.save.cancel", 500)
    _Shiba_WaitGone("keys.save.path", 2000)
    Return SetError($err, 0, $err = 0)
EndFunc

; Deletes a key from the vault. There is no way back.
Func _Shiba_KeyRemove($sName)
    If Not _Shiba_KeySelect($sName) Then Return SetError(@error, @extended, False)
    If Not _Shiba_Press("keys_ui.buttons.remove") Or Not _Shiba_Press("keys_ui.dialog_ui.remove") Then Return SetError(@error, 0, False)
    Local $ok = __ShibaRowGone("keys.item.", $sName)
    Return SetError(@error, 0, $ok)
EndFunc

Func __ShibaRowGone($sPrefix, $sName)
    Local $timer = TimerInit()
    Do
        Sleep(100)
        _Shiba_Find($sPrefix, $sName)
        If @error = 3 And @extended = 0 Then Return True
    Until TimerDiff($timer) >= 4000
    Return SetError(4, 0, False)
EndFunc

; The same list for the keys of servers this computer trusts: [n][1] = host.
Func _Shiba_HostKeyList()
    If Not __ShibaKeyWindow("login.ssh.host_keys", "host_keys_ui.close") Then Return SetError(@error, 0, 0)
    Local $list = __ShibaKeyRows("host_keys.item.")
    Return SetError(@error, @extended, $list)
EndFunc

; Forgets the key of a server: the next connection asks about it again. A host with several
; keys gives @error 3 and @extended 1.
Func _Shiba_HostKeyRemove($sHost)
    _Shiba_HostKeyList()
    If @error Then Return SetError(@error, 0, False)
    Local $path = _Shiba_Find("host_keys.item.", $sHost)
    If @error Then Return SetError(@error, @extended, False)
    If Not _Shiba_IsChecked($path) And Not _Shiba_SetChecked($path, True) Then Return SetError(@error, 0, False)
    If Not _Shiba_Press("host_keys_ui.remove") Or Not _Shiba_Press("host_keys_ui.dialog_ui.remove") Then Return SetError(@error, 0, False)
    Local $ok = __ShibaRowGone("host_keys.item.", $sHost)
    Return SetError(@error, 0, $ok)
EndFunc
