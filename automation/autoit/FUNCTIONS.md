# Functions of Shiba.au3

Made by `automation/autoit/names.py` from the comments in the folder `shiba`, do not edit
by hand. The guide with examples is in [README.md](README.md). `@error` says why a function
failed; `_Shiba_ErrorText` puts it into words.

## Window

The window a script works with. Always one specific window, never one found by a part of a title.

- `_Shiba_Attach($hWindow)`: Everything after this works with this window. @error 1: it is no window of the program.
- `_Shiba_Windows($iProcess)`: All windows of the program that have controls: [0] is the number, the rest are HWNDs.
- `_Shiba_ErrorText($iError)`: An error number in English words.
- `_Shiba_Activate($iTimeout = 3000)`: Brings the attached window to the front. Every click needs it there.
- `_Shiba_Window()`: The attached window, to come back to it after working with another one.

## Element

What is on screen: finding controls by name and reading their names, values and states.

- `_Shiba_Control($sPath)`: The child window of a control that can be used right now. Resolve it again before each use.
- `_Shiba_IsAvailable($sPath)`: Whether a control is on screen and can be clicked now.
- `_Shiba_List($sPrefix = "")`: Result[0] is the number of enabled controls. Dynamic keys are valid only while the corresponding instance is mounted. Enumeration order is unspecified.
- `_Shiba_Element($sPath)`: Everything a script may want to know about one control: see __ShibaDescribe.
- `_Shiba_Elements($sPrefix = "")`: The same for all named controls that begin with $sPrefix, disabled ones included. [0][0] = count, then the six columns of _Shiba_Element.
- `_Shiba_Find($sPrefix, $sText)`: The path of the one control under $sPrefix whose name or value is exactly $sText. Rows have keys that change with every start of the program: look them up by name.
- `_Shiba_GetName($sPath)`: The name of a control as people read it, or a text that has a path, such as log.last.
- `_Shiba_GetValue($sPath)`: The text of a field, the number of a slider, the choice of a list.
- `_Shiba_IsEnabled($sPath)`
- `_Shiba_IsChecked($sPath)`: A ticked box, a chosen tab, row or radio button. @error 14: it has no such state.
- `_Shiba_GetRect($sPath)`: Where a control is on the screen: left, top, width, height. Also for one that is scrolled out of sight.
- `_Shiba_PageText()`: Every plain text of the window, one per line: messages, labels, states. Not what fields hold.

## Input

The mouse, the wheel, the keyboard and the text of fields. Nothing here waits for a result.

- `_Shiba_Click($sPath, $bCtrl = False)`: $bCtrl holds the Ctrl key: one more row for what is chosen already.
- `_Shiba_RightClick($sPath)`: Opens the context menu of a row, a tab or a terminal.
- `_Shiba_DoubleClick($sPath)`
- `_Shiba_Drag($sPath, $dx, $dy)`: Holds the left button from the middle of a control and lets go $dx, $dy pixels from there: dividers, sliders, scroll bars, titles of dialogs.
- `_Shiba_DragTo($sFrom, $sTo)`: Drops one control on another: a file on the other panel, a pane on another pane.
- `_Shiba_Scroll($sPath, $notches, $bSideways = False)`: Positive notches scroll up. WM_MOUSEWHEEL uses screen coordinates.
- `_Shiba_Key($sKey)`: One key for the active window. Text goes through _Shiba_SetText or _Shiba_TerminalType.
- `_Shiba_SetText($sPath, $sText, $bLines = False)`: Replaces the text of a field. Secrets are refused: a person types them. $bLines allows several lines, for fields that take them.

## Action

Whole steps with any control: wait, bring on screen, press, fill in, choose, answer.

- `_Shiba_WaitElement($sPath, $iTimeout = 5000)`: Until a control is there. One that has just come may still be on its way to its place, as everything in a new dialog, and a click would miss it: then this waits until it stands still.
- `_Shiba_WaitGone($sPath, $iTimeout = 5000)`: Until a control is gone. A menu or a dialog that is fading away still swallows a click, so this gives it a moment more.
- `_Shiba_ScrollTo($sList, $sPath, $notches = -2, $iSteps = 60, $bSideways = False)`: Turns the wheel over $sList until $sPath is on screen. Negative notches go down, or to the right with $bSideways, which the row of tabs and wide tables need.
- `_Shiba_SetChecked($sPath, $bOn = True)`: Clicks only when it is needed, and waits for the program to agree.
- `_Shiba_SetNumber($sPath, $nValue)`: A slider or a field with a number.
- `_Shiba_Select($sList, $sEntry)`: Opens a list or a menu and clicks one of its entries, given by the path of the entry.
- `_Shiba_Show($sPath)`: Turns the wheel over whatever holds the control until it can be clicked. @error 16: it is there, but switched off. Rows of long lists exist only near the visible part: use _Shiba_ScrollTo or the search field of the list for them.
- `_Shiba_Press($sPath, $iTimeout = 5000)`: Waits for a control, brings it on screen and clicks it. This is the click to use in scripts.
- `_Shiba_Fill($sPath, $vValue)`: Fills in any control: the text of a field, True or False for a box, a number for a slider, the last word of the entry for a list ("xterm" for terminal.protocol.xterm).
- `_Shiba_FillForm($aFields)`: The same for many: [n][0] = path, [n][1] = value. Stops at the first one that fails, its number is in @extended.
- `_Shiba_WaitDescribed($sPath, $iTimeout = 5000)`: Until the control is part of the page, visible or not, enabled or not.
- `_Shiba_WaitEnabled($sPath, $bOn = True, $iTimeout = 5000)`: Until a control can be used (True) or not any more (False), for buttons that wake up later.
- `_Shiba_WaitValue($sPath, $vValue, $iTimeout = 5000)`: Until the value of a control is exactly this.
- `_Shiba_Menu($sButton, $sEntry, $sInner = "")`: Opens a menu and chooses in it; $sInner is an entry of the menu that opens behind $sEntry.
- `_Shiba_ContextMenu($sPath, $sEntry, $sInner = "")`: The same for the menu that the right button opens over $sPath.
- `_Shiba_DialogClose($iTimeout = 3000)`: Closes the dialog in front with its cross.
- `_Shiba_Question()`: What the program is asking right now, or "" when it asks nothing: vault, host_key, host_key_changed, password, key_password, command, run_many, way_back, agent, unsaved, logout, delete, transfer, paste, confirm.
- `_Shiba_Problems()`: The lines on screen that say what is wrong, one below the other; "" when there are none. After a function that failed they often tell why.

## App

The program itself: start, tools, log, notifications, agents, exit.

- `_Shiba_Start($sProgram, $sArguments = "", $iTimeout = 30000)`: Starts the program, waits for its window and attaches to it. Returns the process number. A locked vault is not an error: see _Shiba_IsLocked and _Shiba_WaitUnlocked.
- `_Shiba_AttachProgram($iProcess, $iTimeout = 5000)`: Attaches to the main window of a running program.
- `_Shiba_AttachTo($sPath, $iProcess = 0)`: Attaches to the window that has this control: a tab may have moved to a window of its own.
- `_Shiba_IsLocked()`: The master password is for a person: a script can only wait for it.
- `_Shiba_WaitUnlocked($iTimeout = 120000)`
- `_Shiba_ToolOpen($sTool)`: One entry of the menus above: serial_connection, telnet_connection, open_remote_filesystem, network_scanner, import_servers, sync, workspaces, run_many, journal, clipboard_history, about_shibboleet; load_profile, save_profile_as, reset_profile, profile_bundles, scan_folder_for_profiles.
- `_Shiba_Status()`: How many servers are connected, as the bottom strip says it, in the language of the program.
- `_Shiba_LogShow($bOn = True)`: Opens or closes the log at the bottom.
- `_Shiba_LogRead($sLevel = "")`: What the log shows now: [0][0] = count, [n][0] = number, [n][1] = info, warning or error, [n][2] = text. The log is opened if needed.
- `_Shiba_LogFilter($sText)`: Shows only lines with this text; "" shows all.
- `_Shiba_LogWait($sText, $iTimeout = 10000)`: Waits for a line of the log that holds this text and returns the line.
- `_Shiba_NotificationList()`: Messages in the corner: [0] = count, then their texts.
- `_Shiba_NotificationsClose()`
- `_Shiba_AgentsPause()`: Every AI agent waits while this is on. Requests of agents are answered by a person only: there is no function for that on purpose.
- `_Shiba_AgentsPanel($bOn = True)`
- `_Shiba_Exit($iTimeout = 8000)`: Leaves the program through its menu. @error 15: it asks about unsaved changes, connections or transfers, and _Shiba_Question says which.

## Profiles

The list of profiles on the left.

- `_Shiba_ProfileList()`: The profiles that are on screen: [0][0] = count, [n][0] = path, [n][1] = name of the profile.
- `_Shiba_ProfileSelect($sName, $iTimeout = 5000)`: Brings a profile on screen through the search field and clicks it. Unsaved changes of another profile keep the program where it is: then this ends with a timeout.
- `_Shiba_NewProfile()`
- `_Shiba_ProfileExists($sName)`
- `_Shiba_ProfileSearch($sText)`: The text of the search field above the list; "" shows everything.
- `_Shiba_ProfileFilter($sFilter, $bOn = True)`: Shows only favourites, connected or failed ones.
- `_Shiba_ProfileCreate($sName, $sAddress, $sUser = "", $iPort = 0)`: A new profile with SSH: fills in the form, saves it and waits until it is in the list. The password is typed by a person, or the server uses a key.
- `_Shiba_ProfileIsChanged()`: Whether the form holds changes that are not saved.
- `_Shiba_ProfileSave($iTimeout = 5000)`
- `_Shiba_ProfileDiscard()`: Goes back to what is saved.
- `_Shiba_ProfileMenu($sName, $sEntry, $sInner = "")`: One entry of the menu of a profile, by its path, with one of an inner menu if needed: "menu.park_list.organize", "app.menus.park_list.move_up".
- `_Shiba_ProfileRename($sName, $sNew)`
- `_Shiba_ProfileDelete($sName)`: Deletes a saved profile with everything in it. There is no way back.
- `_Shiba_ProfileCopy($sName, $sNew, $sAddress)`: A new host with the user, the key and the settings of another one. It is saved at once.
- `_Shiba_ProfileFavourite($sName, $bOn = True)`: The star before the name.
- `_Shiba_ProfileProtect($sName, $bOn = True)`: "Protected server" and "Connect on startup" of the menu.
- `_Shiba_ProfileConnectOnStartup($sName, $bOn = True)`
- `_Shiba_ProfileTag($sName, $sTag)`: The tag that groups and finds profiles; "" takes it away.
- `_Shiba_ProfileDescribe($sName)`: Everything the program says about a profile in one line: address, state, tag.

## Login

The Login tab: address, SSH, the other services of the server, and connecting.

- `_Shiba_LoginSet($sField, $vValue)`: One field of the login page: address, name, user, port, auth, kbdi_fallback, store_password. What is folded away is unfolded first. Passwords are typed by a person.
- `_Shiba_LoginGet($sField)`
- `_Shiba_ServiceList()`: The services of the chosen profile: [0][0] = count, [n][0] = kind, [n][1] = path to put before .user, .open, .remove and so on. The second one of a kind has a number in its path.
- `_Shiba_ServiceFind($sKind, $n = 1)`: The path of the $n-th service of a kind.
- `_Shiba_ServiceAdd($sKind)`: Adds a service to the open profile and returns its path. It is saved with the profile.
- `_Shiba_ServiceSet($sKind, $sField, $vValue, $n = 1)`: One field of a service: user, address, domain, share, workgroup, https, through_ssh, path, settings (serial), more. The settings of the service are unfolded when needed.
- `_Shiba_ServiceGet($sKind, $sField, $n = 1)`
- `_Shiba_ServiceRemove($sKind, $n = 1)`
- `_Shiba_ServiceOpen($sName, $sKind, $iTimeout = 30000, $n = 1)`: Opens a service of a saved profile and returns the number of its tab (_Shiba_TabList). @error 15: the program asks something, @extended as in _Shiba_Connect.
- `_Shiba_HostKeyShown()`: The SHA-256 fingerprint in the question about an unknown server, "" when nothing is asked.
- `_Shiba_HostKeyAccept($sSha256, $bSave = True)`: Accepts an unknown server only when its key is the one the script already knows, for example from the administrator. Anything else is refused: @error 6, and the question stays.
- `_Shiba_BannerClose($iTimeout = 0)`: Closes the greeting of the server if it is there and returns its text.
- `_Shiba_Connect($sName, $iTimeout = 30000)`: Opens a terminal of a saved profile and waits for its pane: [0] = session, [1] = pane. Questions stay on screen for a person: then @error is 15 and @extended is 1 for an unknown host key, 2 for a password, 3 for the passphrase of a key, 4 for a changed host key.
- `_Shiba_WaitTerminal($aBefore, $iTimeout = 30000)`: Waits for a pane that is not in $aBefore, the result of _Shiba_TerminalList. Also useful after a person has answered a question of _Shiba_Connect.
- `_Shiba_Disconnect($sName)`: Ends the connection of the chosen profile. @error 15: the program asks first.

## Editor

The tabs of a profile besides Login: Options, Terminal, SSH, Tunnels, Files, Unlock, Notes.

- `_Shiba_TabSelect($sTab)`
- `_Shiba_EditorShow()`: Back from a terminal or files to the pages of the profile.
- `_Shiba_OptionSet($sPath, $vValue)`: One setting of the open profile, on whatever tab it is: _Shiba_OptionSet("terminal.protocol", "xterm"), _Shiba_OptionSet("options.reconnect", True). _Shiba_ProfileSave keeps it.
- `_Shiba_OptionGet($sPath)`: True or False for a box, otherwise the text, number or choice.
- `_Shiba_NotesSet($sText)`: The page with notes, several lines.
- `_Shiba_NotesGet()`
- `_Shiba_TerminalSize($iColumns, $iRows)`: Width and height of a new terminal, in characters.
- `_Shiba_TunnelList($sSide = "local")`: Rules of the Tunnels tab. $sSide is local (client to server) or remote (server to client). [0][0] = count, [n][0] = path, [n][1] = the row as text.
- `_Shiba_TunnelAdd($sSide, $iPort, $sTarget, $sAddress = "127.0.0.1", $sComment = "")`: Adds a rule: _Shiba_TunnelAdd("local", 8080, "127.0.0.1:80"). It is saved with the profile. @error 6: the program does not accept the values, and nothing is added.
- `_Shiba_TunnelRemove($sSide, $iPort)`: Takes away the rule that listens on this port.

## Terminal

Panes with a terminal: SSH, WinRM, Telnet, serial. Reading needs the switch in the pane menu.

- `_Shiba_TerminalList()`: IDs are unsigned 64-bit numbers. Keep the original decimal strings. [0][0] = count, [n][0] = session, [n][1] = pane.
- `_Shiba_TerminalFocus($iSession, $iPane)`
- `_Shiba_TerminalType($iSession, $iPane, $sText, $bEnter = False)`: Types into one pane the way a person does, after making sure that this pane has the focus. Everything the program asks about a command it asks here too. $bEnter runs the line.
- `_Shiba_TerminalRead($session, $pane)`: The last lines of a pane; the number of commands that have ended is in @extended.
- `_Shiba_WaitText($session, $pane, $text, $timeout = 5000)`: Waits for exactly this text on the screen of a pane and returns the screen.
- `_Shiba_LastOutput($session, $pane, $status)`: The output of the last command that has ended; its number is in @extended.
- `_Shiba_WaitOutput($session, $pane, $after, $status, $timeout = 5000)`: Waits for the command after number $after, see _Shiba_TerminalRead, and returns its output.
- `_Shiba_TerminalShare($iSession, $iPane, $bOn = True)`: Allows or forbids reading this pane. It counts for every program of this computer that can read windows, so switch it off again when the script is done.
- `_Shiba_TerminalRun($iSession, $iPane, $sCommand, $sStatus, $iTimeout = 30000, $sShell = "")`: Runs one command, waits for its end and returns what it printed; $sStatus is the exit code. The shell must mark its commands (OSC 133) or be named: $sShell = "sh" or "powershell". Then the command gets two short lines around it that show where the answer begins and ends; @extended is 1 when the beginning of a long answer is no longer on screen. @error 15: the program asks about the command (_Shiba_Question), a person decides. Reading is allowed only while the command runs. For many commands call _Shiba_TerminalShare before the first one: then it stays allowed, and each of them is faster.
- `_Shiba_TerminalMenu($iSession, $iPane, $sEntry)`: One entry of the menu ... of a pane: search, split_right, split_down, fontsmaller, fontlarger, broadcast, terminalsettings, clear, reconnect, closechannel.
- `_Shiba_TerminalContext($iSession, $iPane, $sEntry)`: One entry of the menu of the right button: paste, selectall, copylastoutput, previousprompt, nextprompt, fileshere, findeverywhere, quietoutput, preparecommands, clearscrollback, palette.
- `_Shiba_TerminalSplit($iSession, $iPane, $sSide = "right", $iTimeout = 15000)`: Splits a pane and returns the number of the new one. $sSide is right or down.
- `_Shiba_TerminalClose($iSession, $iPane, $iTimeout = 5000)`: Ends the shell of one pane; the last one goes with its tab. @error 15: the program asks.
- `_Shiba_TerminalFind($iSession, $iPane, $sText, $sGo = "")`: Searches in one pane; the search stays open. $sGo: next, previous or "" only to mark them.
- `_Shiba_TerminalFindClose($iSession, $iPane)`
- `_Shiba_TerminalKey($iSession, $iPane, $sKey)`: One key for a pane, such as "{UP}" or "^{ENTER}"; "^c" stops a program, "^d" ends the input.
- `_Shiba_TerminalSnippet($iSession, $iPane, $sName, $bRun = False)`: Types a saved snippet into the shell, chosen by its name; $bRun runs it at once. @error 3: no such snippet. @error 15: the program asks whether to run it.
- `_Shiba_TerminalPalette($iSession, $iPane, $sCommand)`: Runs a command of the palette in a pane, named as in palette.command.*: search, splitright, copylastoutput and so on. @error 16: it cannot be used now.

## Files

The two-pane file window and its transfers.

- `_Shiba_FileList()`: Visible entries only. Never resolve a row using part of a name. [0][0] count, then session, pane, entry ID and exact UIA name.
- `_Shiba_FileFind($session, $pane, $name)`
- `_Shiba_FileSelect($iSession, $iPane, $sEntry)`
- `_Shiba_TransferList()`: Transfers on screen: [0][0] = count, [n][0] = path, [n][1] = file, [n][2] = queued, paused, running, waiting, done, failed or target_exists.
- `_Shiba_WaitTransfers($iTimeout = 60000)`: Until nothing on screen is on its way. @error 15: something failed or waits for an answer, its path is in the result. A transfer below the edge of the list is not seen.
- `_Shiba_FilePanes($iSession = "")`: The panes of a file window from left to right: [0] = session, [1] = left, [2] = right. The left one is this computer unless another server was chosen for it.
- `_Shiba_FilesOpen($sName, $iTimeout = 30000)`: Opens the files of a saved profile and waits for both panes, see _Shiba_FilePanes. @error 15: the program asks something, @extended as in _Shiba_Connect.
- `_Shiba_FileReady($iSession, $iPane, $iTimeout = 10000)`: Until the list of a pane stays the same for a moment.
- `_Shiba_FolderGet($iSession, $iPane)`: The folder a pane shows.
- `_Shiba_FolderOpen($iSession, $iPane, $sPath, $iTimeout = 15000)`: Goes to a folder by its full path. @error 3: there is no such folder, the pane stays.
- `_Shiba_FolderError($iSession, $iPane)`: Why the folder of a pane could not be read, "" when all is well.
- `_Shiba_FolderEnter($iSession, $iPane, $sName)`: Goes into a folder of the list by its name.
- `_Shiba_FolderUp($iSession, $iPane)`
- `_Shiba_FolderBack($iSession, $iPane)`
- `_Shiba_FolderRefresh($iSession, $iPane)`
- `_Shiba_FileFilter($iSession, $iPane, $sText)`
- `_Shiba_FileExists($iSession, $iPane, $sName)`: Whether the folder of a pane has this file or folder, also below the edge of the list.
- `_Shiba_FileChoose($iSession, $iPane, $sName, $bAdd = False)`: Chooses one file by its name. $bAdd keeps what is chosen already.
- `_Shiba_FileSend($iSession, $iPane, $sName, $iTimeout = 60000)`: Sends one file or folder to the other pane and waits for the end. @error 15: it failed or the other side has it already, the path of the transfer is returned.
- `_Shiba_FileUpload($iSession, $sName, $iTimeout = 60000)`: From the left pane to the right one and back, by name.
- `_Shiba_FileDownload($iSession, $sName, $iTimeout = 60000)`
- `_Shiba_FileIfExists($iSession, $iPane, $sPolicy)`: What to do when the other side has the file: ask, fail or overwrite.
- `_Shiba_FileMenu($iSession, $sMenu, $sEntry)`: An entry of the menus above the panes: Local is for the left one, Remote for the right one.
- `_Shiba_FileWait($iSession, $iPane, $sName, $bThere = True, $iTimeout = 8000)`: Waits for a name to appear in a pane or to leave it.
- `_Shiba_FileCreate($iSession, $iPane, $sName, $bFolder = False)`
- `_Shiba_FileRename($iSession, $iPane, $sName, $sNew)`
- `_Shiba_FileDelete($iSession, $iPane, $sName)`: Deletes one file or folder, with everything in it. There is no way back on a server.

## Workspace

The tabs above the page, windows of their own, and saved workspaces.

- `_Shiba_TabList()`: Open tabs of this window: [0][0] = count, [n][0] = number for session.N.tab and .close, [n][1] = title.
- `_Shiba_WindowSelect($iTab)`: Brings a tab to the front by its number.
- `_Shiba_WindowClose($iTab, $iTimeout = 5000)`: Closes a tab. The connection stays if something else uses it. @error 15: the program asks.
- `_Shiba_WindowDetach($iTab, $iTimeout = 8000)`: Moves a tab to a window of its own, attaches to that window and returns it. _Shiba_Attach or _Shiba_WindowReturn lead back.
- `_Shiba_WindowReturn($iTimeout = 8000)`: Puts the attached window back among the tabs and attaches to the main window.
- `_Shiba_ProfilesHide($bHide = True)`: Hides the list of profiles to give the tabs the whole window.
- `_Shiba_WorkspaceList()`: Saved sets of tabs: [0][0] = count, [n][0] = key for workspaces.open.KEY, .update. and .delete., [n][1] = name. The window with them stays open.
- `_Shiba_WorkspaceSave($sName)`: Saves the open tabs under a name, or replaces the set that has it.
- `_Shiba_WorkspaceOpen($sName)`: Opens all tabs of a set. They connect one after another: look at _Shiba_TabList.
- `_Shiba_WorkspaceDelete($sName)`

## Settings

The preferences of the program.

- `_Shiba_SettingsOpen($sPage = "")`: Opens the preferences, on one page if given: general, appearance, profiles, terminal, notifications, proxy, assistant, snippets, scanner, updates.
- `_Shiba_SettingsSave()`: Keeps the changes and closes the window.
- `_Shiba_SettingsCancel()`
- `_Shiba_SettingShow($sPath)`: Finds a preference on whatever page it is and brings that page to the front.
- `_Shiba_SettingSet($sPath, $vValue)`: Changes one preference and leaves the window open: _Shiba_SettingsSave keeps the changes. _Shiba_SettingSet("settings_dialogs.fields.restore_sessions", False)
- `_Shiba_SettingGet($sPath)`: True or False for a box, otherwise the text, number or choice.
- `_Shiba_SettingsApply($aSettings)`: Many preferences at once and saved: [n][0] = path, [n][1] = value. When one of them fails, nothing is saved and its number is in @extended.
- `_Shiba_SnippetList()`: Snippets, commands kept under a name: [0][0] = count, [n][0] = number, [n][1] = name.
- `_Shiba_SnippetSet($sName, $sCommand)`: Adds a snippet, or changes the one with this name, and saves.
- `_Shiba_SnippetRemove($sName)`

## Keys

Client keys and the keys of known servers. Passphrases are typed by a person.

- `_Shiba_KeysOpen()`: Opens the window with client keys from the SSH settings of the open profile.
- `_Shiba_KeysClose()`
- `_Shiba_KeyList()`: [0][0] = count, [n][0] = path, [n][1] = name, [n][2] = name with the fingerprint.
- `_Shiba_KeySelect($sName)`: Chooses a key by its name.
- `_Shiba_KeyInfo($sName)`: What the window says about a key: [0] = comment, [1] = SHA-256, [2] = MD5.
- `_Shiba_KeyGenerate($sKind = "ed25519", $sComment = "", $iTimeout = 60000)`: Makes a key without a passphrase of its own; the vault keeps it encrypted. $sKind is rsa, ecdsa, ed25519 or mldsa. Returns the name of the new key.
- `_Shiba_KeyExportPublic($sName, $sFile, $sFormat = "openssh")`: Writes the public half of a key to a new file. $sFormat is openssh or ssh2.
- `_Shiba_KeyRemove($sName)`: Deletes a key from the vault. There is no way back.
- `_Shiba_HostKeyList()`: The same list for the keys of servers this computer trusts: [n][1] = host.
- `_Shiba_HostKeyRemove($sHost)`: Forgets the key of a server: the next connection asks about it again. A host with several keys gives @error 3 and @extended 1.

## Tools

The windows of the Tools menu: many servers, search in all terminals, palette, clipboard, journal, scanner, bundles of profiles, other connections.

- `_Shiba_RunMany($aServers, $sCommand, $iSeconds = 60)`: Runs one command on several connected servers, given by the names of their profiles in an array, and waits for all answers: [0][0] = count, [n][0] = servers with the same answer, [n][1] = done or failed, [n][2] = text (at most 200 lines). @error 15: the program asks about a dangerous command, a person decides.
- `_Shiba_RunManyWait($iTimeout = 65000)`: The answers when every server has given one; also after a person has allowed the command.
- `_Shiba_FindEverywhere($sText, $bMatchCase = False)`: Looks for a text in all open terminals: [0][0] = count, [n][0] = path to click, [n][1] = line. Several panes in one window or several tabs, it does not matter.
- `_Shiba_FindEverywhereClose()`
- `_Shiba_ClipboardList()`: What was copied lately, the newest first as shown: [0][0] = count, [n][0] = number for clipboard.entry.N.copy and .forget. The texts themselves may be secrets: they are not given.
- `_Shiba_ClipboardPause($bOn = True)`: Stops or goes on remembering what is copied, for example before a script copies much.
- `_Shiba_JournalList($sPeriod = "today", $bProblems = False, $sWords = "")`: The work journal: lines of a period (today, week, month, all), only problems if wanted. [0][0] = count, [n][0] = path, [n][1] = what was done and how it ended.
- `_Shiba_JournalNote($sText)`: Adds a note of your own. @error 16: the journal is switched off.
- `_Shiba_ScanStart($sFrom, $sTo, $sPreset = "quick")`: Opens the scanner in a tab and looks for hosts between two addresses.
- `_Shiba_ScanWait($iTimeout = 120000)`: Waits for the end and returns the hosts on screen: [0][0] = count, [n][0] = path of the row without the column, [n][1] = address, [n][2] = name, [n][3] = MAC, [n][4] = open ports.
- `_Shiba_BundleExport($sFile, $iTimeout = 10000)`: All profiles into one new file. Passwords do not go into it.
- `_Shiba_TelnetOpen($sHost, $iPort = 23, $iTimeout = 20000)`: A Telnet terminal without a profile. Returns [session, pane].
- `_Shiba_SerialOpen($sPort, $sSettings = "9600", $iTimeout = 10000)`: A serial port: _Shiba_SerialOpen("COM3", "115200,8,N,1,none"). Returns [session, pane].

## Desktop

Remote desktops, VNC and RDP. The picture inside is only a picture: click in it by place.

- `_Shiba_DesktopWait($iTimeout = 30000)`: The path of the desktop on screen: vnc.screen or rdp.screen.
- `_Shiba_DesktopClick($nX, $nY, $sButton = "left", $iTimes = 1)`: Clicks in the picture; $nX and $nY go from 0 to 1, so 0.5, 0.5 is the middle.
- `_Shiba_DesktopColor($nX = 0.5, $nY = 0.5)`: The color of one place of the picture, to see that something has changed.
- `_Shiba_DesktopCtrlAltDel()`: Ctrl+Alt+Del for a VNC desktop: Windows would keep these keys for itself.
- `_Shiba_DesktopFit($bOn = True)`: The whole desktop in the page, or its real size with scroll bars.
