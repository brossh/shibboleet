# Shiba.au3

Библиотека для управления Shibboleet из AutoIt 3. Скрипт называет элементы по
имени, а не по координатам, поэтому он не зависит от темы, языка и размера окна.

```autoit
#include "Shiba.au3"
If Not _Shiba_AttachProgram(ProcessExists("shibboleet.exe")) Then Exit 1
_Shiba_WaitUnlocked()                       ; пароль хранилища вводит человек

Local $status, $pane = _Shiba_Connect("web")
If @error Then Exit 2
Local $text = _Shiba_TerminalRun($pane[0], $pane[1], "uptime", $status, 30000, "sh")
ConsoleWrite($text & @CRLF & "код " & $status & @CRLF)
```

- [FUNCTIONS.md](FUNCTIONS.md) — все функции по разделам.
- [AUTOMATION-NAMES.md](../../docs/AUTOMATION-NAMES.md) — имена всех элементов.
- [AUTOMATION.md](../../docs/AUTOMATION.md) — правила имён.

## Разделы

`Shiba.au3` подключает всё. Маленькому скрипту хватит одного файла из папки `shiba`:
он сам подключит то, что ему нужно.

| Раздел | Чем занимается | С чего начать |
|---|---|---|
| Window | Окно, с которым работает скрипт | `_Shiba_Attach`, `_Shiba_ErrorText` |
| Element | Что сейчас на экране | `_Shiba_Elements`, `_Shiba_Find`, `_Shiba_GetValue` |
| Input | Мышь, колесо, клавиши | `_Shiba_Click`, `_Shiba_Drag`, `_Shiba_Key` |
| Action | Готовые шаги с любым элементом | `_Shiba_Press`, `_Shiba_Fill`, `_Shiba_Menu`, `_Shiba_Question` |
| App | Запуск, журнал внизу окна, уведомления, выход | `_Shiba_Start`, `_Shiba_LogWait`, `_Shiba_Exit` |
| Profiles | Список профилей слева | `_Shiba_ProfileCreate`, `_Shiba_ProfileSelect` |
| Login | Вкладка «Логин», службы, подключение | `_Shiba_LoginSet`, `_Shiba_ServiceAdd`, `_Shiba_Connect` |
| Editor | Остальные вкладки профиля и туннели | `_Shiba_OptionSet`, `_Shiba_TunnelAdd` |
| Terminal | Терминалы любого вида | `_Shiba_TerminalRun`, `_Shiba_TerminalSplit` |
| Files | Две панели файлов и передачи | `_Shiba_FilesOpen`, `_Shiba_FileUpload` |
| Workspace | Вкладки, отдельные окна, наборы вкладок | `_Shiba_WindowDetach`, `_Shiba_WorkspaceSave` |
| Settings | Настройки программы и сниппеты | `_Shiba_SettingsApply`, `_Shiba_SettingSet` |
| Keys | Ключи и известные серверы | `_Shiba_KeyGenerate`, `_Shiba_HostKeyList` |
| Tools | Много серверов сразу, поиск, сканер, журнал работы | `_Shiba_RunMany`, `_Shiba_ScanStart` |
| Desktop | Экраны VNC и RDP | `_Shiba_DesktopWait`, `_Shiba_DesktopClick` |

Функции верхнего уровня сами открывают нужную страницу, прокручивают, ждут и
проверяют результат. Для остального есть `_Shiba_Press` и `_Shiba_Fill`: они
работают с любым именем из списка.

## Примеры

Новый сервер с туннелем и второй службой:

```autoit
_Shiba_ProfileCreate("web", "web.example", "admin", 22)
_Shiba_ServiceAdd("vnc")
_Shiba_OptionSet("options.reconnect", True)
_Shiba_TunnelAdd("local", 8080, "127.0.0.1:80")
_Shiba_ProfileSave()
```

Отправить файл:

```autoit
Local $files = _Shiba_FilesOpen("web")      ; [0] сессия, [1] левая панель, [2] правая
_Shiba_FolderOpen($files[0], $files[1], "C:\Reports")
_Shiba_FolderOpen($files[0], $files[2], "/srv/reports")
_Shiba_FileUpload($files[0], "today.csv")
If @error Then ConsoleWrite(_Shiba_ErrorText(@error) & @CRLF)
```

Одна команда на нескольких подключённых серверах:

```autoit
Local $servers[2] = ["web", "db"]
Local $answers = _Shiba_RunMany($servers, "uptime")
For $i = 1 To $answers[0][0]
    ConsoleWrite($answers[$i][0] & " | " & $answers[$i][1] & " | " & $answers[$i][2] & @CRLF)
Next
```

Незнакомый сервер, ключ которого вы знаете заранее:

```autoit
Local $before = _Shiba_TerminalList(), $pane = _Shiba_Connect("web")
If @error = 15 And @extended = 1 Then
    If Not _Shiba_HostKeyAccept("SHA256:...") Then Exit 1   ; другой ключ не примет
    $pane = _Shiba_WaitTerminal($before)
EndIf
```

## Ошибки

Функция сообщает о неудаче через `@error`. Сохраните его сразу: следующий вызов
его сбросит. `_Shiba_Problems()` вернёт красные строки с экрана, в них часто
написана причина.

| @error | Что произошло |
|---|---|
| 1 | Нет окна или это окно другой программы |
| 2 | Неверный параметр |
| 3 | Такого элемента, профиля или файла нет, или их несколько |
| 4 | Истекло время ожидания |
| 5 | Окно не впереди или закрыто другим окном |
| 6 | Поле нельзя заполнить: в нём секрет или программа не приняла значение |
| 7 | Windows не ответила на вопрос об элементе |
| 8 | Чтение терминала выключено или временно недоступно |
| 9 | Нет завершённой команды с метками |
| 10 | Работает полноэкранная программа, например `vim` |
| 11 | Ответ больше 65 536 ячеек |
| 12 | Начало ответа уже утрачено |
| 13 | Пропущен ответ, новый номер в `@extended` |
| 14 | У элемента нет состояния «включён» |
| 15 | Программа спрашивает человека; о чём, скажет `_Shiba_Question()` |
| 16 | Элемент есть, но выключен |
| 17 | Сервер защищён: читать его терминал скрипту нельзя |

При `@error` 15 у `_Shiba_Connect` в `@extended`: 1 — сервер незнаком, 2 — нужен
пароль, 3 — нужен пароль ключа, 4 — ключ сервера изменился.

## Что скрипт не может

- Прочитать или ввести пароль, токен и другой секрет: такие поля отвечают ошибкой 6.
- Принять запрос ИИ-агента. Для этого намеренно нет функции.
- Обойти вопрос об опасной команде: он появится, как при ручной работе.
- Видеть содержимое экрана RDP и VNC: это картинка. Щёлкнуть в неё можно.
- Открыть меню значка возле часов: его рисует Windows.

## Полезно знать

- Мышь настоящая: библиотека ставит её на элемент. Пока скрипт работает, её лучше не трогать.
- Ключи строк (`KEY`) новые при каждом запуске программы. Ищите строку по имени.
- Номера сессий храните как строки: они бывают больше, чем число в AutoIt.
- Для чтения терминала в меню панели есть разрешение «Разрешить UIA читать эту
  панель». Пока оно включено, панель видят все программы этого компьютера.
  `_Shiba_TerminalRun` включает его только на время команды. Для других функций
  чтения включите его сами: `_Shiba_TerminalShare($s, $p)`, а потом выключите:
  `_Shiba_TerminalShare($s, $p, False)`.
- Скрипт, который включает только `Shiba.au3`, по-прежнему работает со всеми
  функциями прежней версии.

## Проверки

Папка `tests` проверяет каждый раздел на отдельной тестовой программе со своим
временным хранилищем и серверами внутри. Настоящие профили она не трогает.

```powershell
cargo build --locked -p gui --example automation_window
automation\autoit\tests\run.ps1 -autoit "C:\Program Files (x86)\AutoIt3\AutoIt3_x64.exe"
```

Один раздел: `run.ps1 -tests files,keys`. Более
подробная проверка отдельных элементов лежит в `acceptance.au3`: первое слово —
`controls`, `dialogs`, `files`, `terminal`, `connect`,
`vnc` или `services`.

После новых элементов или функций запустите `python automation/autoit/names.py`.
