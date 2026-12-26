# Third-party notices

Shibboleet vendors third-party code and assets in `third_party/`, `vendor/libtelnet` and `crates/keyring/vendor/`, and depends on many crates from crates.io (see `Cargo.lock`).

This file lists the vendored components and the license each one **declares in its own metadata** (`Cargo.toml` `license` field) or that is **well known for the upstream project**. Entries marked *(upstream, to be verified)* are not declared in this repository and must be confirmed against the upstream project before a release or redistribution.

> **Status:** upstream license texts are only partly present in the source tree (e.g. `third_party/alacritty/alacritty_config*/LICENSE-*`). Several vendored directories carry no `LICENSE` file and the sources have had their comment/header blocks stripped. Restoring upstream license files and copyright headers is an open item for the project owner.

| Component | Path | License | Source |
| :--- | :--- | :--- | :--- |
| Alacritty (config, derive, frontend pieces) | `third_party/alacritty/` | Apache-2.0 OR MIT (declared; `LICENSE-APACHE` / `LICENSE-MIT` present for `alacritty_config*`) | https://github.com/alacritty/alacritty |
| egui_term | `third_party/egui_term/` | MIT (declared) | https://github.com/Harzu/egui_term |
| iTerm2 color schemes (Rust wrapper + scheme files) | `third_party/iterm2-color-schemes/` | MIT (declared) | https://github.com/mbadolato/iTerm2-Color-Schemes |
| putty-fnkeys (PuTTY function-key formatting) | `third_party/putty-fnkeys/`, `third_party/putty/` | MIT (declared) | https://www.chiark.greenend.org.uk/~sgtatham/putty/ |
| lftp-sftp-codec (derived from lftp SFTP code) | `third_party/lftp-sftp-codec/`, `third_party/lftp/` | **GPL-3.0-or-later** (declared) | https://github.com/lavv17/lftp |
| oxideterm-import (derived from the OxideTerm connection import, revision d498aa6e46, modified) | `third_party/oxideterm-import/` | **GPL-3.0-only** (declared; `LICENSE` present) | https://github.com/AnalyseDeCircuit/oxideterm |
| oxideterm-parts (small pieces of OxideTerm, revision d498aa6e46; the changes are listed in its `README.md`) | `third_party/oxideterm-parts/` | **GPL-3.0-only** (declared; `LICENSE` present) | https://github.com/AnalyseDeCircuit/oxideterm |
| Lists of read-only commands and of private files from buffTerm, adapted | `crates/gui/src/core/read_only.rs`, `crates/gui/src/core/private_files.rs` | MIT (text below) | buffTerm, `src-tauri/src/safety.rs` |
| List of private files from electerm, adapted | `crates/gui/src/core/private_files.rs` | MIT (text below) | https://github.com/electerm/electerm |
| winrm-rs 3.1.0 (WinRM client; builds with an older Rust, otherwise not modified) | `third_party/winrm-rs/` | MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE` present) | https://github.com/muchiny/winrm-rs |
| psrp-rs 5.1.1 (PowerShell Remoting, modified: colours, typed questions, size of the window, merging of errors, sessions over standard input) | `third_party/psrp-rs/` | MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE` present) | https://github.com/muchiny/psrp-rs |
| libtelnet | `vendor/libtelnet/` | Public domain (upstream, to be verified) | https://github.com/seanmiddleditch/libtelnet |
| JetBrainsMono Nerd Font | `third_party/nerd-font/` | SIL OFL 1.1 (upstream, to be verified) | https://github.com/ryanoasis/nerd-fonts |
| Font Awesome Free (webfonts + metadata) | `third_party/font-awesome/` | Fonts: SIL OFL 1.1; icons: CC BY 4.0; code: MIT (upstream, to be verified) | https://fontawesome.com/license/free |
| Inter, JetBrains Mono fonts and packaging helpers | `third_party/photocraft/` | Inter and JetBrains Mono: SIL OFL 1.1 (upstream, to be verified) | https://rsms.me/inter/ , https://www.jetbrains.com/lp/mono/ |
| ssh-key, rooste-keys (vendored copies) | `crates/keyring/vendor/` | see each crate's `Cargo.toml` | crates.io |
| dav-server (WebDAV protocol, not modified) | crates.io dependency of `crates/webdav-drive` | Apache-2.0 (declared) | https://github.com/messense/dav-server-rs |
| tr, rspolib, polib (translations, not modified) | crates.io dependencies of `crates/gui` | MIT (declared) | https://github.com/woboq/tr , https://github.com/mondeja/rspolib , https://github.com/brettdong/polib |
| MCP examples | `third_party/mcp/` | see upstream (rmcp examples) | https://github.com/modelcontextprotocol/rust-sdk |

## Project license

Shibboleet itself is licensed under **AGPL-3.0-or-later** (see [`LICENSE`](LICENSE)).

- `oxideterm-import` and `oxideterm-parts` are **GPL-3.0-only** and stay under that license. Section 13 of GPL-3.0 and of AGPL-3.0 allows combining them with Shibboleet; the combined program can be conveyed under version 3 of these licenses only, not under a later one.
- `lftp-sftp-codec` is declared **GPL-3.0-or-later**, which is compatible with AGPL-3.0 (GPLv3 code may be combined with AGPLv3 code; the combined work is conveyed under the AGPL terms).
- Other vendored components are under permissive licenses (MIT / Apache-2.0) or, where marked above, licenses that still need to be verified against upstream.

## MIT License of buffTerm and electerm

Copyright (c) 2026 buffTerm Contributors

Copyright (c) 2017-present electerm

```text
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
