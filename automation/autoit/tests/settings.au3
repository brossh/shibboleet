#include "Fixture.au3"
Begin()
Ok(_Shiba_SettingsOpen("general"), "open")
Ok(_Shiba_SettingsCancel(), "cancel")
Local $was = _Shiba_SettingGet("settings_dialogs.fields.restore_sessions")
Ok(@error = 0, "read a box")
Ok(_Shiba_SettingSet("settings_dialogs.fields.restore_sessions", Not $was) And _Shiba_SettingsSave(), "change and save")
Ok(_Shiba_SettingGet("settings_dialogs.fields.restore_sessions") = Not $was, "it was saved")
Ok(_Shiba_SettingsCancel(), "close")
Local $many[5][2] = [["settings_dialogs.fields.font_size", 16], ["settings.profiles.comfortable", True], ["netscan_tab.options_page.max_in_flight", 64], ["settings_dialogs.fields.show_agent_panel", False], ["settings.closing", "quit"]]
Ok(_Shiba_SettingsApply($many), "five preferences on five pages")
For $i = 0 To 3
    Ok(_Shiba_SettingGet($many[$i][0]) = $many[$i][1], "saved " & $many[$i][0])
Next
Ok(_Shiba_SettingsCancel(), "close again")
Local $wrong[2][2] = [["settings_dialogs.fields.font_size", 20], ["settings_dialogs.fields.nowhere", 1]]
_Shiba_SettingsApply($wrong)
Ok(@error = 3 And @extended = 1, "an unknown one stops everything")
Ok(_Shiba_SettingGet("settings_dialogs.fields.font_size") = 16 And _Shiba_SettingsCancel(), "and nothing was saved")
Local $size[1][2] = [["settings.ui_size", "medium"]]
Ok(_Shiba_SettingsApply($size), "a choice in a list")
Ok(StringLeft(_Shiba_SettingGet("settings.ui_size"), 6) == "Medium" And _Shiba_SettingsCancel(), "the choice is there")
Ok(_Shiba_SettingsSave() = False, "saving without a window fails")
Ok(_Shiba_LogShow(), "log open")
Local $log = _Shiba_LogRead()
Ok(IsArray($log) And $log[0][0] > 0 And StringInStr($log[1][2], "Shibboleet"), "log is readable")
Ok(_Shiba_LogFilter("no such words"), "filter")
$log = _Shiba_LogRead()
Ok($log[0][0] = 0, "nothing matches")
Ok(_Shiba_LogFilter("") And _Shiba_LogShow(False), "log closed")
Ok(_Shiba_Status() <> "", "state of the connections")
Ok(_Shiba_Question() = "" And Not _Shiba_IsLocked(), "nothing is asked")
Ok(_Shiba_Exit(), "exit through the menu")
Done("settings")
