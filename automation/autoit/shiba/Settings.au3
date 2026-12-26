#include-once
; The preferences of the program.
#include "Action.au3"

; Opens the preferences, on one page if given: general, appearance, profiles, terminal,
; notifications, proxy, assistant, snippets, scanner, updates.
Func _Shiba_SettingsOpen($sPage = "")
    If Not StringRegExp($sPage, "^[a-z]*$") Then Return SetError(2, 0, False)
    If Not _Shiba_IsAvailable("settings.cancel") Then
        If Not _Shiba_Press("header.settings") Then Return SetError(@error, 0, False)
        If Not _Shiba_WaitElement("settings.page.appearance") Then Return SetError(@error, 0, False)
        Sleep(120)
    EndIf
    If $sPage = "" Then Return True
    Local $ok = _Shiba_Fill("settings.page." & $sPage, True)
    Return SetError(@error, @extended, $ok)
EndFunc

; Keeps the changes and closes the window.
Func _Shiba_SettingsSave()
    If Not _Shiba_WaitElement("settings.apply", 1500) Then
        ; Nothing has changed.
        Local $same = _Shiba_SettingsCancel()
        Return SetError(@error, 0, $same)
    EndIf
    If Not _Shiba_Press("settings.apply") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone("settings.cancel")
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_SettingsCancel()
    If Not _Shiba_Press("settings.cancel") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone("settings.cancel")
    Return SetError(@error, 0, $ok)
EndFunc

; The page a preference is on.
Func __ShibaPageOf($sPath)
    Local Static $pages[10][2] = [["^settings\.ui_size$|fields\.live_numbers$", ""], ["^settings\.(closing|language|child_windows|logout_behavior|vault_lock)$", "general"], _
        ["^settings\.popup_duration$|fields\.on_(information|warning|error)$", "notifications"], ["^settings\.profiles\.", "profiles"], ["^proxy(_ui)?\.", "proxy"], ["^netscan_tab\.", "scanner"], _
        ["^(mcp|mcp_ui|assistants?|assistants_ui)\.|fields\.(show_)?agent_", "assistant"], ["^settings\.snippet\.|fields\.(add_snippet|fix_line_endings)$", "snippets"], _
        ["fields\.update_feed_url$", "updates"], ["fields\.(font_size|path|choose_a_font_file|default_(cols|rows))$", "terminal"]]
    For $i = 1 To UBound($pages) - 1
        If StringRegExp($sPath, $pages[$i][0]) Then Return $pages[$i][1]
    Next
    Return ""
EndFunc

; Finds a preference on whatever page it is and brings that page to the front.
Func _Shiba_SettingShow($sPath)
    If Not _Shiba_SettingsOpen(__ShibaPageOf($sPath)) Then Return SetError(@error, 0, False)
    If _Shiba_WaitDescribed($sPath, 700) Then Return True
    Local $pages = _Shiba_List("settings.page.")
    If @error Then Return SetError(@error, 0, False)
    For $i = 1 To $pages[0]
        If Not _Shiba_Press($pages[$i]) Then Return SetError(@error, 0, False)
        If _Shiba_WaitDescribed($sPath, 400) Then Return True
    Next
    Return SetError(3, 0, False)
EndFunc

; Changes one preference and leaves the window open: _Shiba_SettingsSave keeps the changes.
; _Shiba_SettingSet("settings_dialogs.fields.restore_sessions", False)
Func _Shiba_SettingSet($sPath, $vValue)
    If Not _Shiba_SettingShow($sPath) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill($sPath, $vValue)
    Return SetError(@error, @extended, $ok)
EndFunc

; True or False for a box, otherwise the text, number or choice.
Func _Shiba_SettingGet($sPath)
    If Not _Shiba_SettingShow($sPath) Then Return SetError(@error, 0, "")
    Local $info = _Shiba_Element($sPath)
    If @error Then Return SetError(@error, @extended, "")
    If $info[2] = "password" Then Return SetError(6, 0, "")
    If $info[2] = "check" Or $info[2] = "radio" Then Return $info[4] = "on"
    Return $info[5]
EndFunc

; Many preferences at once and saved: [n][0] = path, [n][1] = value. When one of them fails,
; nothing is saved and its number is in @extended.
Func _Shiba_SettingsApply(Const ByRef $aSettings)
    If UBound($aSettings, 0) <> 2 Or UBound($aSettings, 2) < 2 Then Return SetError(2, 0, False)
    For $i = 0 To UBound($aSettings) - 1
        If _Shiba_SettingSet($aSettings[$i][0], $aSettings[$i][1]) Then ContinueLoop
        Local $err = @error
        _Shiba_SettingsCancel()
        Return SetError($err, $i, False)
    Next
    Local $ok = _Shiba_SettingsSave()
    Return SetError(@error, 0, $ok)
EndFunc

; Snippets, commands kept under a name: [0][0] = count, [n][0] = number, [n][1] = name.
Func _Shiba_SnippetList()
    If Not _Shiba_SettingsOpen("snippets") Then Return SetError(@error, 0, 0)
    Sleep(150)
    Local $rows = _Shiba_Elements("settings.snippet."), $list[1][2] = [[0, ""]], $match
    If @error Then Return SetError(@error, @extended, 0)
    For $i = 1 To $rows[0][0]
        $match = StringRegExp($rows[$i][0], "^settings\.snippet\.(\w+)\.name$", 1)
        If Not IsArray($match) Then ContinueLoop
        $list[0][0] += 1
        ReDim $list[$list[0][0] + 1][2]
        $list[$list[0][0]][0] = $match[0]
        $list[$list[0][0]][1] = $rows[$i][5]
    Next
    Return $list
EndFunc

Func __ShibaSnippet($sName)
    Local $list = _Shiba_SnippetList()
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $list[0][0]
        If $list[$i][1] == $sName Then Return $list[$i][0]
    Next
    Return SetError(3, 0, "")
EndFunc

; Adds a snippet, or changes the one with this name, and saves.
Func _Shiba_SnippetSet($sName, $sCommand)
    If $sName = "" Or $sCommand = "" Then Return SetError(2, 0, False)
    Local $key = __ShibaSnippet($sName), $err = @error, $before = "|", $list
    If $err And $err <> 3 Then Return SetError($err, 0, False)
    If $err = 3 Then
        $list = _Shiba_SnippetList()
        For $i = 1 To $list[0][0]
            $before &= $list[$i][0] & "|"
        Next
        $err = 0
        If Not _Shiba_Press("settings_dialogs.fields.add_snippet") Then $err = @error
        Sleep(200)
        $list = _Shiba_SnippetList()
        For $i = 1 To $list[0][0]
            If Not StringInStr($before, "|" & $list[$i][0] & "|") Then $key = $list[$i][0]
        Next
        If Not $err And $key = "" Then $err = 4
        If Not $err And Not _Shiba_Fill("settings.snippet." & $key & ".name", $sName) Then $err = @error
    EndIf
    If Not $err And Not _Shiba_SetText("settings.snippet." & $key & ".command", $sCommand, True) Then
        If Not _Shiba_Show("settings.snippet." & $key & ".command") Or Not _Shiba_SetText("settings.snippet." & $key & ".command", $sCommand, True) Then $err = @error
    EndIf
    If $err Then
        _Shiba_SettingsCancel()
        Return SetError($err, 0, False)
    EndIf
    Local $ok = _Shiba_SettingsSave()
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_SnippetRemove($sName)
    Local $key = __ShibaSnippet($sName), $err = @error
    If Not $err And Not _Shiba_Press("settings.snippet." & $key & ".remove") Then $err = @error
    If $err Then
        _Shiba_SettingsCancel()
        Return SetError($err, 0, False)
    EndIf
    Local $ok = _Shiba_SettingsSave()
    Return SetError(@error, 0, $ok)
EndFunc
