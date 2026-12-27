# Keeping a way back in

[The Shibboleet Book](README.md)  /  Chapter 10 of 19

The most expensive mistakes happen at eleven at night to somebody who was absolutely sure they were on the test server. This chapter is for that person.

## The red label

Right-click an important server, open **Organize** and tick **Protected server**. The same setting lives under **Options**. Look for a red stripe in the list and a red label in the terminal title. A risky command can now prompt you before it runs.

[![Protected server warning](images/10-01-protected-server-warning.png)](images/10-01-protected-server-warning.png)

1. Red marks a protected server.
2. See why Shibboleet stopped.
3. Keep the command in the prompt to fix it.
4. Proceed if you understand the consequences.

Read **Why Shibboleet asks**. Many a typo shows up right there. This check sees what you type at a shell prompt. It can’t see inside another program such as a database console.

## A way back

A classic mistake is closing unused ports and, for good measure, the one you signed in through. The machine is fine. You’re locked out. Next comes a long conversation with hosting support.

When Shibboleet detects a firewall, network or SSH configuration change, it can offer a safety net.

[![Timed rollback](images/10-02-timed-rollback.png)](images/10-02-timed-rollback.png)

1. A firewall change triggers a two-minute rollback offer.
2. The countdown begins. Can you reach the site and sign in? If so, click **Keep changes**.

Watch it happen.

![A firewall change with a way back](images/10-wayback.gif)

The server stores the old settings and runs the timer itself. Without confirmation within two minutes it restores them even if you’ve lost the connection. Meanwhile Shibboleet attempts a fresh login and reports success beside the timer.

You can arrange this in advance by right-clicking the terminal and opening the rollback option. It requires Linux and administrator privileges. Rebooting cancels the timer, so don’t reboot during the test.

## Use sudo without typing a long password

The `sudo` prefix requests administrator privileges. Repeated password prompts can make a short password look awfully tempting. Save the password in **Options** instead.

[![A sudo prompt](images/10-03-a-sudo-prompt.png)](images/10-03-a-sudo-prompt.png)

1. The server asks for the administrator password.
2. Click the button below the terminal to supply the saved password.

In a manual terminal, you choose whether to click. The button won’t type it on its own.

> [!NOTE]
> Anyone else who controls the remote account may be able to observe passwords you enter there, whichever client you use.

## Before pressing Enter

- Read the server name in the title bar.
- Before `rm`, use `ls` with the same path and check what matches.
- Make a copy before editing settings, for example `cp nginx.conf nginx.conf.bak`.

---

[← What an assistant may do](09-permissions.md) · [Contents](README.md) · [Server profiles →](11-profiles.md)
