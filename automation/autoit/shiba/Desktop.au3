#include-once
; Remote desktops, VNC and RDP. The picture inside is only a picture: click in it by place.
#include "Action.au3"

; The path of the desktop on screen: vnc.screen or rdp.screen.
Func _Shiba_DesktopWait($iTimeout = 30000)
    Local $timer = TimerInit()
    Do
        If _Shiba_IsAvailable("vnc.screen") Then Return "vnc.screen"
        If _Shiba_IsAvailable("rdp.screen") Then Return "rdp.screen"
        If @error = 1 Then Return SetError(1, 0, "")
        ; An unknown certificate is for a person.
        If _Shiba_IsAvailable("rdp_view.maybe_show_cert_dialog.reject") Then Return SetError(15, 0, "")
        Sleep(100)
    Until TimerDiff($timer) >= $iTimeout
    Return SetError(4, 0, "")
EndFunc

; Clicks in the picture; $nX and $nY go from 0 to 1, so 0.5, 0.5 is the middle.
Func _Shiba_DesktopClick($nX, $nY, $sButton = "left", $iTimes = 1)
    If $nX < 0 Or $nX > 1 Or $nY < 0 Or $nY > 1 Or Not StringRegExp($sButton, "^(left|right|middle)$") Then Return SetError(2, 0, False)
    If Not _Shiba_Activate() Then Return SetError(@error, 0, False)
    Local $path = _Shiba_DesktopWait(0)
    If @error Then Return SetError(@error = 4 ? 3 : @error, 0, False)
    Local $place = WinGetPos(_Shiba_Control($path))
    If Not IsArray($place) Then Return SetError(3, 0, False)
    Local $mode = Opt("MouseCoordMode", 1)
    MouseClick($sButton, $place[0] + Int(($place[2] - 1) * $nX), $place[1] + Int(($place[3] - 1) * $nY), $iTimes, 3)
    Opt("MouseCoordMode", $mode)
    Return True
EndFunc

; The color of one place of the picture, to see that something has changed.
Func _Shiba_DesktopColor($nX = 0.5, $nY = 0.5)
    Local $path = _Shiba_DesktopWait(0)
    If @error Then Return SetError(@error = 4 ? 3 : @error, 0, -1)
    Local $place = WinGetPos(_Shiba_Control($path))
    If Not IsArray($place) Then Return SetError(3, 0, -1)
    Local $mode = Opt("PixelCoordMode", 1), $color = PixelGetColor($place[0] + Int(($place[2] - 1) * $nX), $place[1] + Int(($place[3] - 1) * $nY))
    Opt("PixelCoordMode", $mode)
    Return $color
EndFunc

; Ctrl+Alt+Del for a VNC desktop: Windows would keep these keys for itself.
Func _Shiba_DesktopCtrlAltDel()
    Local $ok = _Shiba_Press("vnc.ctrl_alt_del")
    Return SetError(@error, 0, $ok)
EndFunc

; The whole desktop in the page, or its real size with scroll bars.
Func _Shiba_DesktopFit($bOn = True)
    Local $ok = _Shiba_Press($bOn ? "vnc.fit" : "vnc.native")
    If $ok Then Sleep(200)
    Return SetError(@error, 0, $ok)
EndFunc
