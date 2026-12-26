#include-once
; The list of profiles on the left.
#include "Editor.au3"

; The profiles that are on screen: [0][0] = count, [n][0] = path, [n][1] = name of the profile.
Func _Shiba_ProfileList()
    Local $rows = _Shiba_Elements("profiles.item.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[$rows[0][0] + 1][2]
    $list[0][0] = $rows[0][0]
    For $i = 1 To $rows[0][0]
        $list[$i][0] = $rows[$i][0]
        $list[$i][1] = $rows[$i][5]
    Next
    Return $list
EndFunc

; Brings a profile on screen through the search field and clicks it. Unsaved changes of
; another profile keep the program where it is: then this ends with a timeout.
Func _Shiba_ProfileSelect($sName, $iTimeout = 5000)
    If $sName = "" Then Return SetError(2, 0, False)
    ; A tab with a terminal or files may be in front of the profiles.
    If Not _Shiba_EditorShow() Then Return SetError(@error, 0, False)
    Local $path = __ShibaProfile($sName)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Click($path) Then Return SetError(@error, 0, False)
    Local $timer = TimerInit(), $err = 4
    Do
        Sleep(60)
        If _Shiba_IsChecked($path) And _Shiba_TabSelect("login") And _Shiba_GetValue("login.name") == $sName Then
            $err = 0
            ExitLoop
        EndIf
        If _Shiba_Question() <> "" Then
            $err = 15
            ExitLoop
        EndIf
    Until TimerDiff($timer) >= $iTimeout
    If $err <> 15 And _Shiba_GetValue("profiles.search") <> "" Then _Shiba_ProfileSearch("")
    Return SetError($err, 0, $err = 0)
EndFunc

Func _Shiba_NewProfile()
    If Not _Shiba_Press("profiles.new") Then Return SetError(@error, 0, False)
    If Not _Shiba_WaitElement("login.address") Then Return SetError(@error, 0, False)
    Return True
EndFunc

Func _Shiba_ProfileExists($sName)
    Local $path = __ShibaProfile($sName)
    If @error = 3 Or @error = 4 Then Return False
    Return SetError(@error, 0, $path <> "")
EndFunc

; The row of a profile, brought on screen with the search field when needed.
Func __ShibaProfile($sName)
    If $sName = "" Then Return SetError(2, 0, "")
    Local $path = _Shiba_Find("profiles.item.", $sName)
    If _Shiba_IsAvailable($path) Then Return $path
    If Not _Shiba_ProfileSearch($sName) Then Return SetError(@error, 0, "")
    Local $timer = TimerInit()
    Do
        Sleep(80)
        $path = _Shiba_Find("profiles.item.", $sName)
        If _Shiba_IsAvailable($path) Then Return $path
    Until TimerDiff($timer) >= 1500
    _Shiba_ProfileSearch("")
    Return SetError(3, 0, "")
EndFunc

; The text of the search field above the list; "" shows everything.
Func _Shiba_ProfileSearch($sText)
    Local $ok = _Shiba_Fill("profiles.search", $sText)
    Return SetError(@error, @extended, $ok)
EndFunc

; Shows only favourites, connected or failed ones.
Func _Shiba_ProfileFilter($sFilter, $bOn = True)
    If Not StringRegExp($sFilter, "^(favourites|connected|failed)$") Then Return SetError(2, 0, False)
    Local $path = "profiles.filter." & $sFilter
    If Not _Shiba_Press("profiles.filter") Or Not _Shiba_WaitDescribed($path) Then Return SetError(@error, 0, False)
    Sleep(150)
    If _Shiba_IsChecked($path) = ($bOn = True) Then
        _Shiba_Key("{ESC}")
    ElseIf Not _Shiba_Click($path) Then
        Return SetError(@error, 0, False)
    EndIf
    ; The menu closes behind the click. A filter that is on has a button of its own above the list.
    _Shiba_WaitGone($path, 1500)
    Local $chip = "profiles.filter.clear_" & $sFilter, $ok = $bOn ? _Shiba_WaitElement($chip, 2000) <> 0 : _Shiba_WaitGone($chip, 2000)
    Return SetError(@error, 0, $ok)
EndFunc

; A new profile with SSH: fills in the form, saves it and waits until it is in the list.
; The password is typed by a person, or the server uses a key.
Func _Shiba_ProfileCreate($sName, $sAddress, $sUser = "", $iPort = 0)
    If $sName = "" Or $sAddress = "" Then Return SetError(2, 0, False)
    If _Shiba_ProfileExists($sName) Then Return SetError(2, 1, False)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Press("profiles.new") Or Not _Shiba_WaitElement("login.address") Then Return SetError(@error, 0, False)
    ; The form asks what to do with changes that are not saved.
    If _Shiba_Question() = "unsaved" Then Return SetError(15, 0, False)
    If Not _Shiba_WaitValue("login.address", "", 3000) Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("login.address", $sAddress) Then Return SetError(@error, @extended, False)
    If Not _Shiba_Fill("login.name", $sName) Then Return SetError(@error, @extended, False)
    If $sUser <> "" And Not _Shiba_Fill("login.ssh.user", $sUser) Then Return SetError(@error, @extended, False)
    If $iPort Then
        If Not _Shiba_Fill("login.ssh.settings", True) Or Not _Shiba_Fill("login.ssh.port", $iPort) Then Return SetError(@error, @extended, False)
    EndIf
    Local $ok = _Shiba_ProfileSave()
    Return SetError(@error, 0, $ok)
EndFunc

; Whether the form holds changes that are not saved.
Func _Shiba_ProfileIsChanged()
    Local $changed = _Shiba_IsAvailable("login.discard") Or _Shiba_IsAvailable("login.cancel")
    If Not $changed Then
        ; The buttons come a moment after the change.
        Sleep(200)
        $changed = _Shiba_IsAvailable("login.discard") Or _Shiba_IsAvailable("login.cancel")
    EndIf
    Return SetError($__ShibaWindow And WinExists($__ShibaWindow) ? 0 : 1, 0, $changed)
EndFunc

Func _Shiba_ProfileSave($iTimeout = 5000)
    If Not _Shiba_Press("login.save") Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(80)
        If _Shiba_Question() <> "" Then Return SetError(15, 0, False)
        If Not _Shiba_ProfileIsChanged() Then Return True
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; Goes back to what is saved.
Func _Shiba_ProfileDiscard()
    If Not _Shiba_ProfileIsChanged() Then Return SetError(@error, 0, Not @error)
    Local $path = _Shiba_IsAvailable("login.discard") ? "login.discard" : "login.cancel"
    If Not _Shiba_Press($path) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone($path)
    Return SetError(@error, 0, $ok)
EndFunc

; One entry of the menu of a profile, by its path, with one of an inner menu if needed:
; "menu.park_list.organize", "app.menus.park_list.move_up".
Func _Shiba_ProfileMenu($sName, $sEntry, $sInner = "")
    Local $path = __ShibaProfile($sName)
    If @error Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_ContextMenu($path, $sEntry, $sInner)
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_ProfileRename($sName, $sNew)
    If $sNew = "" Then Return SetError(2, 0, False)
    If Not _Shiba_ProfileMenu($sName, "app.menus.park_list.rename_profile") Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("profile_action.name", $sNew) Or Not _Shiba_Press("app.profile_action_dialogs.rename", 1500) Then
        Local $err = @error
        _Shiba_Press("profile_action.cancel", 500)
        Return SetError($err, 0, False)
    EndIf
    If Not _Shiba_WaitGone("profile_action.name") Then Return SetError(@error, 0, False)
    _Shiba_ProfileSearch("")
    Local $ok = _Shiba_ProfileExists($sNew)
    Return SetError(@error ? @error : ($ok ? 0 : 4), 0, $ok)
EndFunc

; Deletes a saved profile with everything in it. There is no way back.
Func _Shiba_ProfileDelete($sName)
    If Not _Shiba_ProfileMenu($sName, "app.menus.park_list.delete_profile") Then Return SetError(@error, 0, False)
    If Not _Shiba_Press("app.profile_action_dialogs.delete") Then Return SetError(@error, 0, False)
    If Not _Shiba_WaitGone("app.profile_action_dialogs.delete") Then Return SetError(@error, 0, False)
    _Shiba_ProfileSearch("")
    If _Shiba_ProfileExists($sName) Then Return SetError(4, 0, False)
    Return True
EndFunc

; A new host with the user, the key and the settings of another one. It is saved at once.
Func _Shiba_ProfileCopy($sName, $sNew, $sAddress)
    If $sNew = "" Or $sAddress = "" Then Return SetError(2, 0, False)
    If Not _Shiba_ProfileMenu($sName, "profiles.context.new") Then Return SetError(@error, 0, False)
    If Not _Shiba_WaitValue("login.address", "", 3000) Then Return SetError(@error, 0, False)
    If Not _Shiba_Fill("login.address", $sAddress) Or Not _Shiba_Fill("login.name", $sNew) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_ProfileSave()
    Return SetError(@error, 0, $ok)
EndFunc

; The star before the name.
Func _Shiba_ProfileFavourite($sName, $bOn = True)
    Local $path = __ShibaProfile($sName)
    If @error Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_Fill(StringReplace($path, "profiles.item.", "profiles.favourite."), $bOn)
    Return SetError(@error, 0, $ok)
EndFunc

; "Protected server" and "Connect on startup" of the menu.
Func _Shiba_ProfileProtect($sName, $bOn = True)
    Local $ok = __ShibaProfileSwitch($sName, "profile.protected", $bOn)
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_ProfileConnectOnStartup($sName, $bOn = True)
    Local $ok = __ShibaProfileSwitch($sName, "profile.connect_on_startup", $bOn)
    Return SetError(@error, 0, $ok)
EndFunc

Func __ShibaProfileSwitch($sName, $sBox, $bOn)
    Local $row = __ShibaProfile($sName)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_Activate() Or Not _Shiba_RightClick($row) Then Return SetError(@error, 0, False)
    Local $ok = False, $err = 0
    If _Shiba_WaitDescribed("menu.park_list.organize", 2500) Then
        Sleep(150)
        If _Shiba_Press("menu.park_list.organize", 600) And _Shiba_WaitDescribed($sBox, 2500) Then
            Sleep(150)
            If _Shiba_IsChecked($sBox) = ($bOn = True) Then
                $ok = True
            Else
                ; The menu closes behind the click: the box itself cannot tell any more.
                $ok = _Shiba_Click($sBox)
                $err = @error
                Sleep(250)
            EndIf
        Else
            $err = @error
        EndIf
    Else
        $err = @error
    EndIf
    For $n = 1 To 2
        If _Shiba_IsAvailable("menu.park_list.organize") Then
            _Shiba_Key("{ESC}")
            Sleep(150)
        EndIf
    Next
    Return SetError($err, 0, $ok)
EndFunc

; The tag that groups and finds profiles; "" takes it away.
Func _Shiba_ProfileTag($sName, $sTag)
    If Not _Shiba_ProfileMenu($sName, "menu.park_list.organize", "menu.park_list.edit_tag") Then Return SetError(@error, 0, False)
    If Not _Shiba_WaitDescribed("profiles.tag") Or Not _Shiba_Fill("profiles.tag", $sTag) Then Return SetError(@error, 0, False)
    If Not _Shiba_Press("app.menus.park_list.save_tag", 1500) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_WaitGone("app.menus.park_list.save_tag", 1500)
    Return SetError(@error, 0, $ok)
EndFunc

; Everything the program says about a profile in one line: address, state, tag.
Func _Shiba_ProfileDescribe($sName)
    Local $path = __ShibaProfile($sName)
    If @error Then Return SetError(@error, 0, "")
    Local $text = _Shiba_GetName($path)
    Return SetError(@error, 0, $text)
EndFunc
