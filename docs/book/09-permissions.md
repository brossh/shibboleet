# What an assistant may do

[The Shibboleet Book](README.md)  /  Chapter 09 of 19

Before you leave the desk, check what the assistant can do while you’re away.

## Default permissions

|Can run immediately|Needs your approval|Unavailable through MCP|
|---|---|---|
|Inspect ordinary files, logs and server status|Unknown programs and scripts|Retrieve saved passwords or keys|
|Write in temporary folders|Ordinary file edits, deletions, uploads and permission changes|Unlock the vault|
|Write inside a folder you’ve explicitly opened for edits|Administrator actions|Change profiles or settings|
| |Open tunnels|Trust a new host key|

You’ll find this reminder on the page where you enabled MCP.

[![The permissions summary](images/09-01-the-permissions-summary.png)](images/09-01-the-permissions-summary.png)

Shibboleet checks commands against fixed rules. A persuasive explanation won’t sway those rules, but they can miss things. Think of a seat belt. You still need to watch the road. Sensitive text in output may reach the assistant if it goes unrecognised.

## Set a policy for each server

Open the profile’s **Options** page and find the AI permissions dropdown.

[![Server access levels](images/09-02-server-access-levels.png)](images/09-02-server-access-levels.png)

1. Hide this server entirely.
2. Watch the screen and file lists without running commands.
3. Run diagnostic commands that only inspect.
4. Confirm every change.
5. Work independently and ask about risky steps. This is the default.

For example, use the last setting on a test box, confirm changes on production and hide the accounts department’s machine altogether. Tokens have a level too. The stricter limit wins.

## Avoid clicking Allow forty times

If the agent is rebuilding a website, the file edit card lets you allow further edits in that folder for the rest of the session. Deletes, permission changes and uploads still need approval.

Protected servers don’t offer this shortcut. Check the agents panel for open folders and revoke a grant with the × beside it.

You can also allow one program or one script for the session. Change even one character of the script and Shibboleet asks again.

## Administrator commands

With a saved `sudo` password the assistant can request a command using `sudo`. Review the full command once. If approved, Shibboleet supplies the password without giving it to the agent.

## What happened over lunch?

Enable the activity log in settings. Open it under **Tools → Activity log**.

[![Activity log](images/09-03-activity-log.png)](images/09-03-activity-log.png)

1. Choose a time range.
2. Filter by server.
3. Show failures only.
4. Add your own note between entries.
5. Export a report.

Entries include time, server, command, reason and outcome. This log omits file contents and successful command output. Shibboleet redacts passwords it recognises. The report comes in handy when a client asks what you did on Thursday.

## An assistant on another computer

By default Shibboleet listens on this computer only. To allow another machine on your trusted network, set the listening address to your computer’s private network address and port. Keep the port off the public internet.

---

[← An AI assistant on your server](08-ai-assistant.md) · [Contents](README.md) · [Keeping a way back in →](10-safeguards.md)
