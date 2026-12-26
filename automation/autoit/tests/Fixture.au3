#include-once
#include "..\Shiba.au3"

; Starts the isolated test program for one check, never the real one, and closes it at the end.
Global $fixture = 0, $window = 0

Func Begin($mode = "")
    If ProcessExists("automation_window.exe") Then Exit 7
    EnvSet("SHIBA_FIXTURE_SECONDS", "240")
    OnAutoItExitRegister("CloseFixture")
    $fixture = _Shiba_Start(@ScriptDir & "\..\..\..\target\debug\examples\automation_window.exe", $mode)
    Ok($fixture, "the program started")
    $window = _Shiba_Window()
EndFunc

; Must be called right behind the function it checks: it tells @error and @extended.
Func Ok($ok, $what, $err = @error, $extra = @extended)
    ConsoleWrite(($ok ? "OK " : "FAIL ") & $what & ($ok ? "" : "  @error " & $err & " (" & _Shiba_ErrorText($err) & "), @extended " & $extra) & @CRLF)
    If $ok Then Return
    ConsoleWrite("question: " & _Shiba_Question() & ", problems: " & _Shiba_Problems() & @CRLF)
    Local $paths = _Shiba_List()
    If IsArray($paths) Then
        For $i = 1 To $paths[0]
            ConsoleWrite("  " & $paths[$i] & @CRLF)
        Next
    EndIf
    Exit 1
EndFunc

; The function has to refuse with this error.
Func Refused($code, $what, $err = @error)
    Ok($err = $code, $what & " (error " & $code & ")", $err)
EndFunc

; The key of the server inside the test program is new every time: a script for a real
; server would compare it with one it knows. Here only the function itself is checked.
Func ConnectFirst($name)
    Local $before = _Shiba_TerminalList(), $pane = _Shiba_Connect($name)
    Ok(@error = 15 And @extended = 1, "an unknown server is a question")
    Local $key = _Shiba_HostKeyShown()
    Ok(StringLen($key) > 40, "its fingerprint is readable")
    _Shiba_HostKeyAccept("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
    Refused(6, "another key is not accepted")
    Ok(_Shiba_HostKeyAccept($key), "the known key is accepted")
    $pane = _Shiba_WaitTerminal($before)
    Ok(IsArray($pane), "terminal")
    Return $pane
EndFunc

Func Done($what)
    ConsoleWrite("PASS " & $what & @CRLF)
    Exit 0
EndFunc

Func CloseFixture()
    If Not $fixture Or Not ProcessExists($fixture) Then Return
    WinClose($window)
    If ProcessWaitClose($fixture, 4) Then Return
    ; Only the process this script has started.
    ProcessClose($fixture)
EndFunc
