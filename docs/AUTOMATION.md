# Shiba UI contract v1

The public name is an ASCII path starting with `shiba.`. Each segment is a
lowercase English identifier or an opaque instance key. Names are assigned by
the feature owner, never translated or derived from coordinates, egui hashes,
source locations, captions or row indices. Keep published paths stable.
An incompatible change requires a new contract version. The library accepts
the suffix without `shiba.`.

## Scope and lifetime

Start at a particular top-level HWND. Resolve again after every transition,
including detach, reconnect, opening a dialog, sorting and scrolling. Only
currently mounted controls exist. A missing, ambiguous or disabled target
must fail explicitly. Never fall back to a desktop-wide search or the first
match. Use the same names in every language.

| Scope | Address convention |
|---|---|
| Main window | header.tools, header.profile, header.settings |
| Profiles | profiles.new, profiles.search, profiles.filter, profiles.item.KEY |
| Editor | tabs.login, tabs.options, tabs.terminal, tabs.ssh, tabs.tunnels, tabs.files, tabs.unlock, tabs.notes |
| Login | login.address, login.name, login.ssh.user, login.ssh.auth, login.save, login.connect |
| Extra services | login.service.KEY.PROTOCOL.user, login.service.KEY.PROTOCOL.settings |
| Workspace | workspace.tabs, workspace.editor, session.WINDOW.tab, session.WINDOW.close |
| Console | session.KEY.terminal.PANE.surface, .find, .split_down, .split_right |
| File browser | session.KEY.files.PANE.path, .up, .list, .item.ENTRY |
| Transfer | session.KEY.files.PANE.transfers.item.JOB |
| Dialog | dialog.title and dialog.close; of a second dialog opened beside it dialog.2.title and dialog.2.close; settings.page.appearance, settings.ui_size, settings.apply |
| Dividers | profiles.resize, agents.resize, status.log.resize, workspace.divider.KEY, session.KEY.files.PANE.transfers.resize |
| Columns | session.KEY.files.PANE.column.name, transfers.column.file, scanner.width.address: the line behind the column |
| Slider | PATH is the bar, PATH.value the number beside it |
| Lists of a window | workspaces.open.KEY, ports.PORT.copy, works.N.stop, quiet.show_again.N: the action first or last, the row in between, never the same name in two rows |
| Texts to read | log.last, status.connection, host_key.sha256, banner.text, run_many.answer.KEY.text |
| What is wrong | problem.KEY: every red or yellow line that explains a refusal |
| Bottom strip | status.mcp, agents.panel, agents.pause |

Every control a person can press, choose or type into has a name; the full
list is in [AUTOMATION-NAMES.md](AUTOMATION-NAMES.md), made by
`automation/autoit/names.py`. Texts that a script needs, messages, states and
fingerprints, have a name in UIA only (`automation::text`), since they are no
target for the mouse. Other plain text, table headers without an action and
the scroll bars of ordinary lists have none: read text through UIA, and scroll
with the wheel over the list, which has a name (`editor.body`, `profiles.list`).
These names of lists are published as anchor windows only, not in UIA. Rows without an identity of their own, such as the rules of the
tunnel editor or the words to highlight, are numbered from 1 in the order they
are shown; look again after adding or removing one.

Profile keys are process-local
hashes of the profile list identity. A window serial is distinct from a
connection ID: several windows can share one connection. Session and pane
keys live until close, even when reordered. Entries currently use the visible
directory and entry name hashed with a per-process seed. A replacement under
the same name can reuse the key. It is not proof of file identity.
Resolve visible names in the specified container, scroll virtual lists and
re-query before acting. A rename invalidates the old entry. Do not put
addresses, paths, usernames, terminal output or credentials into identifiers.

Treat a terminal surface as one focusable endpoint. Never model cells as
buttons. Check the owning session and pane immediately before input. A
terminal settings page is not a shell. File operations must use the existing
selection, overwrite and conflict dialogs. Never export secrets, auto-accept
agent requests or introduce a privileged alternative command path.

## Windows

AccessKit author_id maps to UI Automation AutomationId. Keep the accessible
name localized. UIA IDs do not create child HWNDs. The main viewport also
publishes enabled controls through transparent, non-activating children of
class ShibaAnchor. The window text is the selector. Au3Info's instance number
is transient. Resolve by class and text each time. Detached viewports try to
match a single native window on the UI thread by title and client dimensions.
Reattach to that HWND after detaching. Ambiguous matches are unavailable.
Disabled widgets may be visible through UIA
without a corresponding HWND. Run acceptance with stock Au3Info.

A row says more than its translated name in the UIA value: a profile row has
the exact profile name, a transfer one of `queued`, `paused`, `running`,
`waiting`, `done`, `failed`, `target_exists`.

In test builds a guard (`automation::audit`) watches every window that any
interface test draws. A control without a name, or a name used twice on one
screen, fails that test. After adding controls run
`python automation/autoit/names.py` as well. The headless Rust test
`automation_contract_across_editor_tabs` checks the initial editor pages at
1200×800. The Windows scripts in
`automation/autoit` use real HWNDs: `tests/run.ps1` checks every part of the
library, `acceptance.au3` single controls. They must not be run in parallel.

## Terminal read contract

The pane menu controls an opt-in UIA ValuePattern on the terminal surface.
This permission applies to **all local UIA clients** with access to the
window. It is independent of MCP. It is a convenience switch, not an
authentication boundary. A local program able to operate the GUI can also
operate the switch. Treat the screen and command output as sensitive.
The redaction filter is best effort. Values are absent by default and while
the pane is protected. A new pane starts with sharing off.

The read-only BSTR has six fields separated by U+001F. They are `SH1`,
the decimal number of accepted OSC 133 D completions for this pane, the exit
code or `?`, availability, the live screen, and the last output. The live
screen follows the terminal independently of the user's scroll position.
These are rendered grid contents with soft wraps joined and trailing blanks
removed. Terminal escapes and overwritten progress lines are not preserved.
Only `ok` denotes a complete result, which may be empty. Other states are
`none` (no completion), `alt` (alternate screen), `expired` (range missing)
and `limit` (over 65,536 grid cells measured as rows times columns).
The result is reconstructed from retained lines. It is not a permanent log.
Markers are supplied by the remote application and can be forged.

Read the current sequence before starting a command. Compare sequences only
for the same window, session and pane. Re-enumerate on reconnect. A sequence
gap means an intermediate output is no longer available. Without shell
integration, use a bounded wait for specific visible text. Do not infer an
exit status from prompt text.
