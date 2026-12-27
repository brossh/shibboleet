# An AI assistant on your server

[The Shibboleet Book](README.md)  /  Chapter 08 of 19

Tools like Claude Code can read logs, track down errors and edit settings. Now comes the uncomfortable bit. Do you really want to give one your server? Assistants make mistakes too.

Shibboleet sits between them. The assistant requests an action. Routine checks can run straight away. When an action needs your approval, Shibboleet stops and shows you a card. You can let the assistant use a connection without handing it the server password.

They speak MCP, a standard for connecting AI tools to other programs. You need about as much knowledge of its internals as you need of USB to plug in a mouse.

## Switch it on

Click **MCP off** at the bottom of the window to open the right settings page.

[![MCP settings](images/08-01-mcp-settings.png)](images/08-01-mcp-settings.png)

1. The master switch. With it off, agents cannot connect here.
2. The endpoint. `127.0.0.1` means this computer only.
3. Issue a separate token for each assistant.

## Give the assistant a pass

It needs the address and a token, a long password that identifies the caller.

[![Issue a token](images/08-02-issue-a-token.png)](images/08-02-issue-a-token.png)

1. Name the assistant and set its maximum permissions.
2. Limit access to one server for a week.
3. Copy the token now. You won’t see it a second time.
4. Copy the endpoint address below it too.

There’s a shared token, but a dedicated one is easier to limit. Give it a week and only the servers it needs. It expires even if you forget to revoke it.

## Connect the assistant

**Copy configuration** gives you a configuration snippet containing the endpoint and token. It looks like this.

```json
{
  "mcpServers": {
    "shibboleet": {
      "url": "http://127.0.0.1:8765/mcp",
      "headers": { "Authorization": "Bearer YOUR_TOKEN" }
    }
  }
}
```

Paste it into your AI client’s private configuration file. Search its help for “MCP server” and “HTTP” to find the location.

For Claude Code on Windows, the command looks like this. Replace the placeholder privately. Be aware that your shell may save command history.

```powershell
claude mcp add --transport http shibboleet http://127.0.0.1:8765/mcp --header "Authorization: Bearer YOUR_TOKEN"
```

> [!WARNING]
> **Treat the token as a password.** Keep it out of chats, email and projects you push to GitHub. If it leaks, revoke the assistant’s token in settings and create a new one.

Leave Shibboleet running with the vault unlocked.

## Your first conversation

Connect to the server and ask in plain English.

> Find out why orders on Shop are failing with a payment error. Don’t change anything.

Now watch.

[![An agent at work](images/08-03-an-agent-at-work.png)](images/08-03-an-agent-at-work.png)

1. The agent explains what it’s doing.
2. See each command, time and result.
3. The same commands appear in your terminal as they run.

Watch it happen.

![An assistant works in your terminal and is paused](images/08-work.gif)

Click in the terminal at any point to take over. **Agents** at the bottom opens the panel on the right.

## A request to change something

The assistant wants to restart the web server. Shibboleet pauses for a decision.

[![Review a command](images/08-04-review-a-command.png)](images/08-04-review-a-command.png)

1. The agent’s own explanation. Decide whether it makes sense.
2. Why Shibboleet stopped the command.
3. The command being requested.
4. Write a reply.
5. **Decide later** leaves it pending in the panel.
6. **Reject**.
7. **Allow**.

The agent wrote the explanation. Read the actual command in the white box before you agree. File edits show the difference line by line.

[![Review an edit](images/08-05-review-an-edit.png)](images/08-05-review-an-edit.png)

1. Check the file and number of changed lines.
2. Red lines go away. Green lines replace them.
3. Allow the edit if it’s right.

## How to disagree

[![A conversation about changes](images/08-06-a-conversation-about-changes.png)](images/08-06-a-conversation-about-changes.png)

1. The agent proposes changing shop hours on the website. Check the difference and approve.
2. Changed your mind? Look for **Undo** beside the action.
3. Now it wants to delete pictures. Explain why and reject.
4. The folder survives and the agent gets your reply word for word.

Watch it happen.

![Allowing one change and rejecting another](images/08-agent.gif)

**Answer to the agent** may be the most useful field here. A bare “no” leaves it guessing. Try “Keep those pictures, we still need them. Move them to `/srv/site/old` instead.”

Undo applies to supported file changes. You can’t un-restart a service.

## Not now

Click **Decide later** to dismiss the card. The request won’t run while it waits.

[![Pending actions](images/08-07-pending-actions.png)](images/08-07-pending-actions.png)

1. Find the request in the agents panel.
2. The counter at the bottom reminds you.

## Everybody stop

[![Pause agents](images/08-08-pause-agents.png)](images/08-08-pause-agents.png)

1. Agents stay paused until you click **Resume agents**.
2. The panel confirms the pause.
3. Your deferred request is still there.

**Pause agents** interrupts current work and blocks new actions. Only you can resume. Actions already completed stay completed.

---

[← File permissions and transfer details](07-file-details.md) · [Contents](README.md) · [What an assistant may do →](09-permissions.md)
