# Connect to a server

[The Shibboleet Book](README.md)  /  Chapter 02 of 19

SSH lets you use another computer’s command line over an encrypted connection. It’s how most Linux servers are managed. For a password login, get the address, username and password from your hosting provider or administrator.

[![Your first SSH session in four frames](images/02-01-your-first-ssh-session-in-four-frames.png)](images/02-01-your-first-ssh-session-in-four-frames.png)

1. Enter the address, username and password.
2. Check the server’s identity and save its key if it matches.
3. The square turns green. Open the terminal.
4. You’re on the server. Time to work.

Watch it happen.

![A first session from an empty form to a shell](images/02-first.gif)

That’s the whole chapter in four frames. Let’s slow it down.

## Fill in the form

Click **New** above the server list.

[![New SSH profile](images/02-02-new-ssh-profile.png)](images/02-02-new-ssh-profile.png)

1. Enter a hostname like `shop.example.com` or an IP address. Paste `admin@shop.example.com:22` and Shibboleet will pull it apart for you.
2. Give it a name you’ll recognise in the list.
3. Enter your account name on the server.
4. Choose how to sign in, for example with a password or key.
5. Enter the password or leave it blank to be asked when you connect.
6. Click **Save and connect**.

Leave the name blank and the address becomes the label. When the list grows, **Shop** is easier to spot than an IP address.

## Who answered?

[![Host key verification](images/02-03-host-key-verification.png)](images/02-03-host-key-verification.png)

1. Compare the fingerprint with the one from your provider or administrator.
2. **Accept and Save** remembers the verified key.
3. **Accept for This Connection** trusts it just this once.
4. **Cancel** backs out before signing in.

That long string identifies the server’s host key. Someone posing as your server with a different key will present a different fingerprint. Look yours up in the hosting dashboard or ask your administrator over a trusted channel. Save it only when it matches.

> [!WARNING]
> **Did the fingerprint change?** Shibboleet warns you. A reinstall is a common explanation. Confirm that with whoever manages the machine before accepting the new key.

## You’re in

[![A connected profile](images/02-04-a-connected-profile.png)](images/02-04-a-connected-profile.png)

1. **Open terminal** gives you a shell.
2. **Open files** browses the server.
3. Disconnect.
4. Expand port, key, proxy and one-time code settings.
5. The connection count now reads one.

Look for a green square beside the server and two new buttons in the SSH row. Next time, double-click the server in the list.

[![Inside a terminal](images/02-05-inside-a-terminal.png)](images/02-05-inside-a-terminal.png)

1. Click inside the dark area and type.
2. Search previous output.
3. Split right for a second terminal alongside this one.
4. Split down for one below.
5. Open the menu for everything else.
6. Close just this tab with its ×.
7. Disconnect from the server entirely.

First time here? Try these three commands. They only look.

```bash
ls -la      # What’s in this directory?
df -h       # How much disk space is free?
uptime      # How long has the server been up, and how busy is it?
```

## Other ways to sign in

[![Sign-in methods](images/02-06-sign-in-methods.png)](images/02-06-sign-in-methods.png)

1. Password, the familiar option.
2. A key can save typing and improve security.
3. An SSH agent is a separate program on your computer that already holds your keys.
4. With keyboard-interactive login the server asks questions, perhaps for a code from your phone.

**None** means the server lets you in without authentication. You might meet that on old equipment in a locked room. Spend ten minutes on [SSH keys instead of passwords](04-ssh-keys.md) when you can.

## The arrow at the end of the row

[![Extra SSH options](images/02-07-extra-ssh-options.png)](images/02-07-extra-ssh-options.png)

1. Port. Leave it at 22 unless you were given another.
2. Store the password in the encrypted vault.
3. Manage keys.
4. Set up a proxy or jump host.
5. Review trusted host keys.
6. Enter the one-time password secret to generate codes here.
7. Find less common options like traffic masking and port knocking for servers that require it.

The secret in step 6 is the one you originally scanned as a QR code. Enter it here and you can leave your phone in your pocket. Remember that both sign-in factors now live in the same vault.

---

[← First launch](01-first-launch.md) · [Contents](README.md) · [Life in the terminal →](03-terminal.md)
