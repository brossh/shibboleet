# Life in the terminal

[The Shibboleet Book](README.md)  /  Chapter 03 of 19

Just about any client can sign you in. The differences start to matter three hours later.

## Copy and paste

Ctrl+C has meant “stop” in terminals since the seventies. That’s why copying takes a Shift key.

|Keys|Action|
|---|---|
|Ctrl+Shift+C|Copy the selection|
|Ctrl+Shift+V or Shift+Insert|Paste|
|Ctrl+C|Interrupt the running program|
|Shift+PageUp or Shift+PageDown|Scroll back or forward|

Those are Shibboleet’s terminal shortcuts. Other keystrokes go to the server. Use the title bar and right-click menu for everything else. The multiline paste prompt is annoying right up to the day you have the wrong thing on the clipboard.

## Put several shells in one window

[![Three terminal panes](images/03-01-three-terminal-panes.png)](images/03-01-three-terminal-panes.png)

1. Work on the left.
2. Follow the shop’s live log on the right. New lines appear by themselves.
3. Check the memory in a third pane below.

Watch it happen.

![Splitting a terminal](images/03-split.gif)

The two split buttons open a shell to the right or below. Drag the divider to resize or double-click it to equalise the panes. Drag a pane by its title bar. The blue title shows where your typing goes.

Try leaving a log running in one pane while you make changes in another. You’ll see the effect straight away.

## Type once on several servers

Open three terminals and select **Broadcast input** from the pane menu.

[![Broadcast mode](images/03-02-broadcast-mode.png)](images/03-02-broadcast-mode.png)

1. Every pane carries a warning. Every keystroke goes to all of them. Switch it off when you’re done!

Watch it happen.

![Typing into three terminals at once](images/03-broadcast.gif)

For a single command, **Run on several servers** in [Tools](16-tools.md) is usually easier.

## Find something that scrolled past

[![Search scrollback](images/03-03-search-scrollback.png)](images/03-03-search-scrollback.png)

1. Type to highlight all matches.
2. Next match.
3. Previous match.
4. Close search.

The search runs locally on existing output. Forgot which terminal you saw it in? Right-click and choose **Find in all terminals**.

[![Search across sessions](images/03-04-search-across-sessions.png)](images/03-04-search-across-sessions.png)

1. Enter the text.
2. Search every open terminal.
3. Click a result to jump to the line in context.

## Two different menus

The last button on the title bar opens the pane menu.

[![Pane menu](images/03-05-pane-menu.png)](images/03-05-pane-menu.png)

1. Reconnect here and keep the old output.
2. Open another shell alongside.
3. Send input to every terminal.
4. Give an AI agent this specific pane.
5. Adjust cursor, font and scrollback.
6. Clear the screen and its history.

Right-click inside the terminal for a longer menu.

[![Right-click menu](images/03-06-right-click-menu.png)](images/03-06-right-click-menu.png)

1. Prepare the next command or a whole list.
2. Arrange a fallback before risky network changes.
3. Pick a snippet, which is a saved command.
4. Save the screen contents to a file.
5. Search the list of terminal actions.

### Take commands one at a time

A tutorial gives you seven commands. Either you keep switching windows or you paste all seven, number three fails and the last four are already off and running.

[![Prepare commands](images/03-07-prepare-commands.png)](images/03-07-prepare-commands.png)

1. Paste three commands. Nothing has reached the server yet.
2. The first is done. Edit or skip the second if needed.
3. All three ran in order. The archive is ready.

Watch it happen.

![Running a list one command at a time](images/03-prepare.gif)

Use **Prepare commands** to send them one by one and inspect each result. You can also write the next command while the current one runs.

### Save the commands you keep retyping

Give a weekly command a name under **Settings → Snippets**.

[![Command templates](images/03-08-command-templates.png)](images/03-08-command-templates.png)

1. Save the command with double braces around the variable part.
2. Right-click in a terminal and pick a saved command.
3. When asked for the service, enter `nginx`.
4. Check the line and press Enter.

Watch it happen.

![Using a snippet](images/03-snippet.gif)

For example, `systemctl restart {{service}}` prompts for the service name and fills it in for you.

### Hide repetitions

Four hundred identical log entries and one that matters? Choose **Show output without repeats**.

[![Condensed output](images/03-09-condensed-output.png)](images/03-09-condensed-output.png)

1. Six identical lines become one marked ×6.
2. Select a line to hide similar lines.
3. Copy what remains.

You’re looking at a copy. The terminal stays as it was.

## Hover for an explanation

[![Dotted underlines](images/03-10-dotted-underlines.png)](images/03-10-dotted-underlines.png)

1. Rest your pointer over an underlined number.
2. See which port it represents and what’s listening.

You can also identify process 4132 or find out which saved server owns an address.

## What changed since last time?

[![Changes since last login](images/03-11-changes-since-last-login.png)](images/03-11-changes-since-last-login.png)

1. Look for a summary at the top.
2. Expand it.
3. Within seconds you can see a stopped service, growing disk use and a change to the web server configuration.

Shibboleet compares the server with its state at your previous login. No line means no notable changes were detected. It remembers names and numbers for this comparison without reading file contents.

## Make the terminal comfortable

[![Terminal settings](images/03-12-terminal-settings.png)](images/03-12-terminal-settings.png)

1. Cursor shape.
2. Lines of scrollback.
3. Font size.
4. Line spacing.
5. Confirm multiline pastes to prevent accidents.
6. Copy shell integration code to mark command boundaries.

Put the lines from **Copy snippet** (6) in `~/.bashrc` on the server. Once your shell loads them, Shibboleet knows where each command starts and ends. Right-click to copy just the last command’s output or jump between commands.

## When the connection drops

Choose **Reconnect** in the pane menu. A new session opens in the same pane and directory with the earlier output above it. For automatic reconnect, see **Options** in [Profile settings](12-profile-settings.md).

Programs running in the old session may have stopped. Start long jobs inside `tmux` or `screen` so you can come back to them.

---

[← Connect to a server](02-connect.md) · [Contents](README.md) · [SSH keys instead of passwords →](04-ssh-keys.md)
