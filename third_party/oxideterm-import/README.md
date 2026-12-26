# oxideterm-import

Reads the saved servers of other programs so that BroSSH can offer them for import.

## Origin

Derived from [OxideTerm](https://github.com/AnalyseDeCircuit/oxideterm), revision `d498aa6e46`, folder
`crates/connection/oxideterm-connections/` (`src/connection_import.rs`, `src/connection_import/`, `src/secret.rs`
and `tests/fixtures/connection_import/`).
Copyright (c) 2026 OxideTerm contributors. License: GPL-3.0-only, see `LICENSE`. This crate stays under that
license.

## Changes for BroSSH (2026-12-23)

- New: `src/lib.rs` (public functions, default places on Windows) and `src/tests.rs`.
- Left out: AI import, export, Transmit, PuTTY and WinSCP (BroSSH reads those itself), saving to OxideTerm's
  connection and key stores, duplicate handling, and copying private key files. `export.rs` keeps its name but only
  holds the helpers for reading bookmark files.
- A password is now part of the entry it belongs to. In addition to MobaXterm, Remote Desktop Manager and XTerminal,
  passwords are taken where they are plain text (CSV, Tabby) or Base64 (FileZilla). All others are only marked
  as unreadable, and empty password fields no longer count as saved ones.
- Notes, and Telnet where a program names the protocol.
- A missing user name stays empty instead of becoming the Windows user, `root` or `anonymous`.
- SecureCRT: ports in `.ini` files are hexadecimal, the SSH port has its own setting, other protocols are skipped,
  and escaped characters in XML are kept.
- Limits for file size, folder depth, number of files and unpacked archives; links are not followed.
  Broken entries and files in a folder are skipped.
- Error texts are fixed sentences and never quote the file.
