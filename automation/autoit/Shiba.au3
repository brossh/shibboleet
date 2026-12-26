#include-once

; Shiba.au3: Shibboleet from AutoIt 3. This one include brings everything; a script that needs
; little can include one file of the folder shiba instead. See README.md.
;
;   Window     the window, errors in words        Profiles   the list on the left
;   Element    names, values, states              Login      address, SSH, services, connecting
;   Input      mouse, wheel, keys, text           Editor     Options, Terminal, SSH, Files, Unlock, Notes, Tunnels
;   Action     wait, press, fill in, menus        Terminal   panes, commands and their answers
;   App        start, tools, log, notifications   Files      two panes, transfers
;   Settings   preferences                        Workspace  tabs, own windows, saved sets
;   Keys       client keys and host keys          Desktop    VNC and RDP
;   Tools      scanner, journal, many servers, search, clipboard, bundles
#include "shiba\Window.au3"
#include "shiba\Element.au3"
#include "shiba\Input.au3"
#include "shiba\Action.au3"
#include "shiba\App.au3"
#include "shiba\Profiles.au3"
#include "shiba\Login.au3"
#include "shiba\Editor.au3"
#include "shiba\Terminal.au3"
#include "shiba\Files.au3"
#include "shiba\Workspace.au3"
#include "shiba\Settings.au3"
#include "shiba\Keys.au3"
#include "shiba\Tools.au3"
#include "shiba\Desktop.au3"
