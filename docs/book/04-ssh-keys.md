# SSH keys instead of passwords

[The Shibboleet Book](README.md)  /  Chapter 04 of 19

Automated password guesses go on around the clock. Somewhere a machine is trying `123456` again. That particular trick doesn’t work against key-only login.

A key pair has two halves. Keep the private key with you. Put the public key on the server. Think of handing out padlocks and keeping the only key that opens them. Anyone can see a padlock.

## Make a key

Expand the arrow at the end of the SSH row and click **Client key manager**.

[![Create and export a key](images/04-01-create-and-export-a-key.png)](images/04-01-create-and-export-a-key.png)

1. The list is empty. Choose **Generate key**.
2. Select Ed25519, choose a passphrase and label the key so you know whose it is.
3. Select the new key and click **Export**.
4. Export the public half in OpenSSH format. That’s what goes on the server.

Watch it happen.

![Creating a key and exporting its public half](images/04-key.gif)

Ed25519 is a good starting point. Older servers may need RSA. The last choice, ML-DSA-44 + Ed25519, is a post-quantum hybrid for compatible servers (OpenSSH 10.6 or newer).

The passphrase is optional inside the encrypted vault. It’s especially useful if you plan to export the private key to a file.

## Install the public key

Sign in with your password for now. Replace `ssh-ed25519 AAAA…` with the entire exported public line and run these two commands.

```bash
mkdir -p ~/.ssh && chmod 700 ~/.ssh
echo 'ssh-ed25519 AAAA… Tea shop laptop' >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys
```

Use **two** arrows, `>>`. A single `>` replaces the whole file, taking everyone else’s keys with it.

## Try signing in

[![Key login](images/04-02-key-login.png)](images/04-02-key-login.png)

1. Switch **Password** to **Key** in the profile.
2. Pick the key from the list.
3. Save and open a terminal.
4. You’re in without typing the server password.

> [!TIP]
> Keep the password session open until a fresh login works. If something is wrong you still have a way in to fix it.

## The other list of keys

**Host key manager** holds the fingerprints you trusted on your first visits.

[![Remembered servers](images/04-03-remembered-servers.png)](images/04-03-remembered-servers.png)

1. Review trusted servers.
2. Forget a server to trigger verification next time.

After a confirmed reinstall, remove the old entry and verify the replacement key with the administrator on your next visit.

---

[← Life in the terminal](03-terminal.md) · [Contents](README.md) · [Files over SFTP →](05-sftp.md)
