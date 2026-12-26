#include-once
; The two-pane file window and its transfers.
#include "Login.au3"

; Visible entries only. Never resolve a row using part of a name.
; [0][0] count, then session, pane, entry ID and exact UIA name.
Func _Shiba_FileList()
    Local $items = __ShibaDescendants()
    If @error Then Return SetError(@error, @extended, 0)
    Local $length = 0, $count = 0, $rows[1][4]
    If $items.Length($length) <> 0 Then Return SetError(7, 5, 0)
    Local $tag = __ShibaUnused(20, "BeforeName") & "CurrentName hresult(bstr*);" & __ShibaUnused(5, "BeforeId") & "CurrentAutomationId hresult(bstr*);"
    Local $ptr, $el, $id, $name, $match
    For $index = 0 To $length - 1
        If $items.GetElement($index, $ptr) <> 0 Or Not $ptr Then ContinueLoop
        $el = ObjCreateInterface($ptr, $__ShibaElementIID, $tag)
        If Not IsObj($el) Or $el.CurrentAutomationId($id) <> 0 Then ContinueLoop
        $match = StringRegExp($id, "^shiba\.session\.(\d+)\.files\.(\d+)\.item\.([0-9a-f]+)$", 1)
        If Not IsArray($match) Then ContinueLoop
        If $el.CurrentName($name) <> 0 Or $name = "" Then ContinueLoop
        If Not _Shiba_Control(StringTrimLeft($id, 6)) Then ContinueLoop
        $count += 1
        ReDim $rows[$count + 1][4]
        For $j = 0 To 2
            $rows[$count][$j] = $match[$j]
        Next
        $rows[$count][3] = $name
    Next
    $rows[0][0] = $count
    Return $rows
EndFunc

Func _Shiba_FileFind($session, $pane, $name)
    Local $rows = _Shiba_FileList()
    If @error Then Return SetError(@error, @extended, "")
    Local $key = ""
    For $i = 1 To $rows[0][0]
        If $rows[$i][0] == String($session) And $rows[$i][1] == String($pane) And $rows[$i][3] == $name Then
            If $key <> "" Then Return SetError(3, 1, "")
            $key = $rows[$i][2]
        EndIf
    Next
    If $key = "" Then Return SetError(3, 0, "")
    Return $key
EndFunc

Func _Shiba_FileSelect($iSession, $iPane, $sEntry)
    If Not StringRegExp(String($iSession), "^\d+$") Or Not StringRegExp(String($iPane), "^\d+$") Or Not StringRegExp($sEntry, "^[a-f0-9]+$") Then Return SetError(2, 0, False)
    If Not _Shiba_Click("session." & $iSession & ".files." & $iPane & ".item." & $sEntry) Then Return SetError(@error, 0, False)
    Return True
EndFunc

; Transfers on screen: [0][0] = count, [n][0] = path, [n][1] = file, [n][2] = queued, paused,
; running, waiting, done, failed or target_exists.
Func _Shiba_TransferList()
    Local $rows = _Shiba_Elements("session.")
    If @error Then Return SetError(@error, @extended, 0)
    Local $list[1][3] = [[0, "", ""]]
    For $i = 1 To $rows[0][0]
        If Not StringRegExp($rows[$i][0], "^session\.\d+\.files\.\d+\.transfers\.item\.\d+$") Then ContinueLoop
        $list[0][0] += 1
        ReDim $list[$list[0][0] + 1][3]
        $list[$list[0][0]][0] = $rows[$i][0]
        $list[$list[0][0]][1] = $rows[$i][1]
        $list[$list[0][0]][2] = $rows[$i][5]
    Next
    Return $list
EndFunc

; Until nothing on screen is on its way. @error 15: something failed or waits for an answer,
; its path is in the result. A transfer below the edge of the list is not seen.
Func _Shiba_WaitTransfers($iTimeout = 60000)
    Local $timer = TimerInit(), $list, $busy
    Do
        $list = _Shiba_TransferList()
        If @error Then Return SetError(@error, @extended, "")
        $busy = False
        For $i = 1 To $list[0][0]
            Switch $list[$i][2]
                Case "failed", "target_exists"
                    Return SetError(15, 0, $list[$i][0])
                Case "queued", "running", "waiting"
                    $busy = True
            EndSwitch
        Next
        If Not $busy Then Return ""
        Sleep(200)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; The panes of a file window from left to right: [0] = session, [1] = left, [2] = right.
; The left one is this computer unless another server was chosen for it.
Func _Shiba_FilePanes($iSession = "")
    Local $paths = _Shiba_List("session."), $match, $found[3] = ["", "", ""], $left = 0, $place, $count = 0
    If @error Then Return SetError(@error, 0, 0)
    For $i = 1 To $paths[0]
        $match = StringRegExp($paths[$i], "^session\.(\d+)\.files\.(\d+)\.path$", 1)
        If Not IsArray($match) Or ($iSession <> "" And $match[0] <> String($iSession)) Then ContinueLoop
        $place = WinGetPos(_Shiba_Control($paths[$i]))
        If Not IsArray($place) Then ContinueLoop
        $count += 1
        $found[0] = $match[0]
        If $count = 1 Then
            $found[1] = $match[1]
            $left = $place[0]
        ElseIf $place[0] < $left Then
            $found[2] = $found[1]
            $found[1] = $match[1]
        Else
            $found[2] = $match[1]
        EndIf
    Next
    If $count <> 2 Then Return SetError(3, $count, 0)
    Return $found
EndFunc

; Opens the files of a saved profile and waits for both panes, see _Shiba_FilePanes.
; @error 15: the program asks something, @extended as in _Shiba_Connect.
Func _Shiba_FilesOpen($sName, $iTimeout = 30000)
    If Not _Shiba_ProfileSelect($sName) Then Return SetError(@error, @extended, 0)
    If Not _Shiba_WaitDescribed("login.ssh.open_files", 1000) Then Return SetError(3, 0, 0)
    __ShibaOpenTab("login.ssh.open_files", $iTimeout)
    If @error Then Return SetError(@error, @extended, 0)
    Local $timer = TimerInit(), $panes, $ask
    Do
        $ask = __ShibaLoginQuestion()
        If $ask Then Return SetError(15, $ask, 0)
        _Shiba_BannerClose()
        $panes = _Shiba_FilePanes()
        If Not @error And _Shiba_FileReady($panes[0], $panes[2], 2000) Then Return $panes
        Sleep(120)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, 0)
EndFunc

Func __ShibaFiles($iSession, $iPane)
    If Not StringRegExp(String($iSession), "^\d+$") Or Not StringRegExp(String($iPane), "^\d+$") Then Return SetError(2, 0, "")
    Return "session." & $iSession & ".files." & $iPane & "."
EndFunc

; Until the list of a pane stays the same for a moment.
Func _Shiba_FileReady($iSession, $iPane, $iTimeout = 10000)
    Local $base = __ShibaFiles($iSession, $iPane), $timer = TimerInit(), $last = "", $now, $rows, $path
    If @error Then Return SetError(2, 0, False)
    Do
        $path = _Shiba_GetValue($base & "path")
        $rows = _Shiba_List($base & "item.")
        If IsArray($rows) And $path <> "" Then
            $now = $path & "|" & $rows[0]
            If $rows[0] Then $now &= $rows[1]
            If $now == $last Then Return True
            $last = $now
        EndIf
        Sleep(200)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

; The folder a pane shows.
Func _Shiba_FolderGet($iSession, $iPane)
    Local $base = __ShibaFiles($iSession, $iPane)
    If @error Then Return SetError(2, 0, "")
    Local $path = _Shiba_GetValue($base & "path")
    Return SetError(@error, @extended, $path)
EndFunc

; Goes to a folder by its full path. @error 3: there is no such folder, the pane stays.
Func _Shiba_FolderOpen($iSession, $iPane, $sPath, $iTimeout = 15000)
    Local $base = __ShibaFiles($iSession, $iPane)
    If @error Or $sPath = "" Then Return SetError(2, 0, False)
    If Not _Shiba_Activate() Or Not _Shiba_SetText($base & "path", $sPath) Then Return SetError(@error, 0, False)
    _Shiba_Key("{ENTER}")
    Sleep(250)
    If Not _Shiba_FileReady($iSession, $iPane, $iTimeout) Then Return SetError(@error, 0, False)
    ; The field keeps a path that did not open; reading the folder again shows the real one.
    If Not _Shiba_Press($base & "refresh") Then Return SetError(@error, 0, False)
    Sleep(150)
    If Not _Shiba_FileReady($iSession, $iPane, $iTimeout) Then Return SetError(@error, 0, False)
    ; A line above the list says why the folder did not open.
    If _Shiba_FolderError($iSession, $iPane) <> "" Then Return SetError(3, 0, False)
    If __ShibaFolder(_Shiba_FolderGet($iSession, $iPane)) = __ShibaFolder($sPath) Then Return True
    Return SetError(3, 0, False)
EndFunc

; Why the folder of a pane could not be read, "" when all is well.
Func _Shiba_FolderError($iSession, $iPane)
    Local $base = __ShibaFiles($iSession, $iPane)
    If @error Then Return SetError(2, 0, "")
    Local $text = _Shiba_GetName($base & "error")
    Return SetError(@error = 3 ? 0 : @error, 0, $text)
EndFunc

Func __ShibaFolder($sPath)
    $sPath = StringRegExpReplace(StringReplace($sPath, "\", "/"), "/+$", "")
    Return $sPath = "" ? "/" : $sPath
EndFunc

; Goes into a folder of the list by its name.
Func _Shiba_FolderEnter($iSession, $iPane, $sName)
    Local $base = __ShibaFiles($iSession, $iPane), $before = _Shiba_FolderGet($iSession, $iPane)
    If @error Then Return SetError(@error, 0, False)
    Local $row = __ShibaFileRow($iSession, $iPane, $sName)
    If @error Then Return SetError(@error, @extended, False)
    If Not _Shiba_DoubleClick($row) Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(100)
        If Not (_Shiba_FolderGet($iSession, $iPane) == $before) Then
            If _Shiba_GetValue($base & "filter") <> "" Then _Shiba_SetText($base & "filter", "")
            Local $ok = _Shiba_FileReady($iSession, $iPane)
            Return SetError(@error, 0, $ok)
        EndIf
    Until TimerDiff($timer) >= 8000
    Return SetError(4, 0, False)
EndFunc

Func _Shiba_FolderUp($iSession, $iPane)
    Local $ok = __ShibaFolderButton($iSession, $iPane, "up")
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_FolderBack($iSession, $iPane)
    Local $ok = __ShibaFolderButton($iSession, $iPane, "back")
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_FolderRefresh($iSession, $iPane)
    Local $ok = __ShibaFolderButton($iSession, $iPane, "refresh")
    Return SetError(@error, 0, $ok)
EndFunc

Func __ShibaFolderButton($iSession, $iPane, $sButton)
    Local $base = __ShibaFiles($iSession, $iPane)
    If @error Then Return SetError(2, 0, False)
    If Not _Shiba_Press($base & $sButton) Then Return SetError(@error, 0, False)
    Sleep(200)
    Local $ok = _Shiba_FileReady($iSession, $iPane)
    Return SetError(@error, 0, $ok)
EndFunc

; The row of a file with exactly this name, found with the filter of the pane when the row is
; not on screen. The filter then stays, _Shiba_FileFilter with "" shows everything again.
Func __ShibaFileRow($iSession, $iPane, $sName)
    If $sName = "" Then Return SetError(2, 0, "")
    If Not _Shiba_Activate() Then Return SetError(@error, 0, "")
    Local $base = __ShibaFiles($iSession, $iPane), $key = _Shiba_FileFind($iSession, $iPane, $sName)
    If @error = 0 Then Return $base & "item." & $key
    If @error <> 3 Or @extended Then Return SetError(@error, @extended, "")
    If Not _Shiba_FileFilter($iSession, $iPane, $sName) Then Return SetError(@error, 0, "")
    Local $timer = TimerInit()
    Do
        Sleep(100)
        $key = _Shiba_FileFind($iSession, $iPane, $sName)
        If @error = 0 Then Return $base & "item." & $key
    Until TimerDiff($timer) >= 1500
    _Shiba_FileFilter($iSession, $iPane, "")
    Return SetError(3, 0, "")
EndFunc

Func _Shiba_FileFilter($iSession, $iPane, $sText)
    Local $base = __ShibaFiles($iSession, $iPane)
    If @error Then Return SetError(2, 0, False)
    Local $ok = _Shiba_Fill($base & "filter", $sText)
    If $ok Then Sleep(150)
    Return SetError(@error, @extended, $ok)
EndFunc

; Whether the folder of a pane has this file or folder, also below the edge of the list.
Func _Shiba_FileExists($iSession, $iPane, $sName)
    __ShibaFileRow($iSession, $iPane, $sName)
    Local $err = @error
    If _Shiba_GetValue(__ShibaFiles($iSession, $iPane) & "filter") <> "" Then _Shiba_FileFilter($iSession, $iPane, "")
    If $err = 3 Then Return False
    Return SetError($err, 0, $err = 0)
EndFunc

; Chooses one file by its name. $bAdd keeps what is chosen already.
Func _Shiba_FileChoose($iSession, $iPane, $sName, $bAdd = False)
    Local $row = __ShibaFileRow($iSession, $iPane, $sName)
    If @error Then Return SetError(@error, @extended, False)
    If $bAdd And _Shiba_IsChecked($row) Then Return True
    If Not _Shiba_Click($row, $bAdd) Then Return SetError(@error, 0, False)
    Local $timer = TimerInit()
    Do
        Sleep(40)
        If _Shiba_IsChecked($row) Then Return True
    Until TimerDiff($timer) >= 2000
    Return SetError(4, 0, False)
EndFunc

; Sends one file or folder to the other pane and waits for the end.
; @error 15: it failed or the other side has it already, the path of the transfer is returned.
Func _Shiba_FileSend($iSession, $iPane, $sName, $iTimeout = 60000)
    Local $before = _Shiba_TransferList(), $known = "|", $now, $mine = "", $timer
    If @error Then Return SetError(@error, 0, "")
    For $i = 1 To $before[0][0]
        $known &= $before[$i][0] & "|"
    Next
    If Not _Shiba_FileChoose($iSession, $iPane, $sName) Then Return SetError(@error, 0, "")
    If Not _Shiba_Press(__ShibaFiles($iSession, $iPane) & "transfer") Then Return SetError(@error, 0, "")
    $timer = TimerInit()
    Do
        Sleep(100)
        $now = _Shiba_TransferList()
        If @error Then ContinueLoop
        For $i = 1 To $now[0][0]
            If $mine = "" And $now[$i][1] == $sName And Not StringInStr($known, "|" & $now[$i][0] & "|", 1) Then $mine = $now[$i][0]
            If $now[$i][0] <> $mine Then ContinueLoop
            If $now[$i][2] = "failed" Or $now[$i][2] = "target_exists" Then Return SetError(15, 0, $mine)
            If $now[$i][2] = "done" Then
                If _Shiba_GetValue(__ShibaFiles($iSession, $iPane) & "filter") <> "" Then _Shiba_FileFilter($iSession, $iPane, "")
                Return $mine
            EndIf
        Next
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, $mine)
EndFunc

; From the left pane to the right one and back, by name.
Func _Shiba_FileUpload($iSession, $sName, $iTimeout = 60000)
    Local $panes = _Shiba_FilePanes($iSession)
    If @error Then Return SetError(@error, 0, "")
    Local $path = _Shiba_FileSend($iSession, $panes[1], $sName, $iTimeout)
    Return SetError(@error, @extended, $path)
EndFunc

Func _Shiba_FileDownload($iSession, $sName, $iTimeout = 60000)
    Local $panes = _Shiba_FilePanes($iSession)
    If @error Then Return SetError(@error, 0, "")
    Local $path = _Shiba_FileSend($iSession, $panes[2], $sName, $iTimeout)
    Return SetError(@error, @extended, $path)
EndFunc

; What to do when the other side has the file: ask, fail or overwrite.
Func _Shiba_FileIfExists($iSession, $iPane, $sPolicy)
    Local $base = __ShibaFiles($iSession, $iPane)
    If @error Or Not StringRegExp($sPolicy, "^[a-z_]+$") Then Return SetError(2, 0, False)
    Local $ok = _Shiba_Fill($base & "if_exists", $sPolicy)
    Return SetError(@error, @extended, $ok)
EndFunc

; An entry of the menus above the panes: Local is for the left one, Remote for the right one.
Func _Shiba_FileMenu($iSession, $sMenu, $sEntry)
    If Not StringRegExp($sMenu, "^(window|local|remote|queue|log)$") Or Not StringRegExp($sEntry, "^[a-z_]+$") Then Return SetError(2, 0, False)
    Local $panes = _Shiba_FilePanes($iSession)
    If @error Then Return SetError(@error, 0, False)
    Local $menu = __ShibaFiles($iSession, $panes[2]) & "menu." & $sMenu
    Local $ok = _Shiba_Menu($menu, $menu & "." & $sEntry)
    Return SetError(@error, 0, $ok)
EndFunc

; The dialogs behind the menus belong to the right pane.
Func __ShibaFileDialog($iSession, $sField, $sValue)
    Local $panes = _Shiba_FilePanes($iSession)
    If @error Then Return SetError(@error, 0, False)
    Local $base = __ShibaFiles($iSession, $panes[2]), $err = 0
    If $sField <> "" Then
        If Not _Shiba_WaitElement($base & $sField) Then Return SetError(@error, 0, False)
        If Not _Shiba_SetText($base & $sField, $sValue) Then $err = @error
    EndIf
    If Not $err And Not _Shiba_Press($base & "dialogs.confirm.action") Then $err = @error
    If Not $err And Not _Shiba_WaitGone($base & "dialogs.confirm.action", 8000) Then $err = @error
    If $err Then
        _Shiba_Press($base & "dialogs.confirm.cancel", 500)
        Return SetError($err, 0, False)
    EndIf
    Return True
EndFunc

Func __ShibaSide($iSession, $iPane)
    Local $panes = _Shiba_FilePanes($iSession)
    If @error Then Return SetError(@error, 0, "")
    If String($iPane) = $panes[1] Then Return "local"
    If String($iPane) = $panes[2] Then Return "remote"
    Return SetError(2, 0, "")
EndFunc

; Waits for a name to appear in a pane or to leave it.
Func _Shiba_FileWait($iSession, $iPane, $sName, $bThere = True, $iTimeout = 8000)
    Local $timer = TimerInit(), $there
    Do
        $there = _Shiba_FileExists($iSession, $iPane, $sName)
        If Not @error And $there = $bThere Then Return True
        Sleep(200)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, False)
EndFunc

Func _Shiba_FileCreate($iSession, $iPane, $sName, $bFolder = False)
    Local $side = __ShibaSide($iSession, $iPane)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_FileMenu($iSession, $side, $bFolder ? "new_folder" : "new_file") Then Return SetError(@error, 0, False)
    If Not __ShibaFileDialog($iSession, "dialog.name", $sName) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_FileWait($iSession, $iPane, $sName)
    Return SetError(@error, 0, $ok)
EndFunc

Func _Shiba_FileRename($iSession, $iPane, $sName, $sNew)
    Local $side = __ShibaSide($iSession, $iPane)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_FileChoose($iSession, $iPane, $sName) Then Return SetError(@error, 0, False)
    If Not _Shiba_FileMenu($iSession, $side, "rename") Then Return SetError(@error, 0, False)
    If Not __ShibaFileDialog($iSession, "dialog.rename", $sNew) Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_FileWait($iSession, $iPane, $sNew)
    Return SetError(@error, 0, $ok)
EndFunc

; Deletes one file or folder, with everything in it. There is no way back on a server.
Func _Shiba_FileDelete($iSession, $iPane, $sName)
    Local $side = __ShibaSide($iSession, $iPane)
    If @error Then Return SetError(@error, 0, False)
    If Not _Shiba_FileChoose($iSession, $iPane, $sName) Then Return SetError(@error, 0, False)
    If Not _Shiba_FileMenu($iSession, $side, "delete") Then Return SetError(@error, 0, False)
    If Not __ShibaFileDialog($iSession, "", "") Then Return SetError(@error, 0, False)
    Local $ok = _Shiba_FileWait($iSession, $iPane, $sName, False)
    Return SetError(@error, 0, $ok)
EndFunc
