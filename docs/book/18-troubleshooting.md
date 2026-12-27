# Troubleshooting

[The Shibboleet Book](README.md)  /  Chapter 18 of 19

Expand **Log** at the bottom first. Half the time the answer is already there.

## I can’t sign in

**It waits and eventually gives up.** Check the address, port and whether the server is on. At work a proxy or firewall may be in the way.

**Connection refused.** The computer answered, but SSH isn’t accepting connections on that port. Ask whoever gave you access which port to use.

**Password rejected.** Check your keyboard layout and Caps Lock. The eye beside the field shows what you typed. Many servers disallow password login for `root`. Use an ordinary account or a key.

**It worked yesterday. Today the key is different.** The server may have been rebuilt or someone may be impersonating it. Verify the change first. See [Connect to a server](02-connect.md).

**The server won’t accept my key.** Make sure the public half is a single line in `~/.ssh/authorized_keys` for the account you’re actually signing in to.

## Files

**Permission denied.** Your account lacks the required access. See [File permissions and transfer details](07-file-details.md).

**A script complains about `^M`.** See the line endings section in that same chapter.

**A transfer has stalled.** Right-click it. It may be waiting for an overwrite decision.

## Terminal

**I can’t type.** Click inside the terminal. Still stuck? You might have pressed Ctrl+S, the old pause shortcut. Ctrl+Q resumes output.

**My typing appears in every window.** Turn off **Broadcast input** in the pane menu.

**The screen is gibberish.** A binary file may have been printed to the terminal. Type `reset` and press Enter even if you can’t see the letters.

## Assistant

**It can’t connect.** Check in order that Shibboleet is running, MCP is enabled, the whole token was copied and it hasn’t expired.

**It says the server doesn’t exist.** The server may be set to **No access** or missing from the token’s allowed list.

**It’s frozen.** It may be waiting for you. Look for a yellow pending decision message at the bottom and check whether agents are paused.

## I forgot my master password

The old vault can’t be unlocked without it. You’ll need a new vault and will have to enter the servers again. That’s why it pays to keep a safe copy of the password with your documents.

---

[← Application settings](17-settings.md) · [Contents](README.md) · [Glossary →](19-glossary.md)
