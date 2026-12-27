# First launch

[The Shibboleet Book](README.md)  /  Chapter 01 of 19

Shibboleet needs somewhere to keep your server passwords. It calls this safe a **vault**. You open it with a master password.

[![Creating and unlocking the vault](images/01-01-creating-and-unlocking-the-vault.png)](images/01-01-creating-and-unlocking-the-vault.png)

1. Choose a master password. Enter it again to catch typos.
2. Click **Create vault**.
3. The window opens. The list on the left is empty because you haven’t added a server yet.
4. Next time you’ll only need to type the password once.

Watch it happen.

![Creating a vault](images/01-vault.gif)

Use at least eight characters. A few unrelated words are easier to remember than `Xk9$mP2` and can be harder to guess.

> [!WARNING]
> **There’s no password reset.** Shibboleet doesn’t keep a copy. Even the author can’t unlock your vault for you. Keep a safe copy, perhaps on paper with your important documents.

On the left is your future server list. On the right is a blank form. We’ll fill it in next.

## Finding your way around

Here’s the same window a few servers later.

[![The main window](images/00-01-the-main-window.png)](images/00-01-the-main-window.png)

1. Find a server in the profile list.
2. The first tab is always **Profile editor**. Terminals, files and other tabs follow.
3. Settings for the selected server. You’ll use **Login** most often.
4. The **Tools**, **Profile** and **Settings** menus.
5. Open **Log** to see what happened and what went wrong.
6. Count the connected servers.
7. Check agent access, see what agents are doing or pause them all.

Everything opens in tabs. Open a terminal, get a tab. Open files, get another. Return to **Profile editor** whenever you want to change a setting. It stays put.

Too many tabs? The list button at the start of the row shows them in a column. The button next to it hides the server list to give the terminal the whole window.

## Stepping away

The vault locks half an hour after you unlock it and when you lock Windows. You’ll need the master password again, but open terminals keep running. Change the interval in [Application settings](17-settings.md).

---

[Contents](README.md) · [Connect to a server →](02-connect.md)
