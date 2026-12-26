# oxideterm-parts

Small independent pieces of [OxideTerm](https://github.com/AnalyseDeCircuit/oxideterm), revision `d498aa6e46`.
Copyright (c) 2026 OxideTerm contributors. License: GPL-3.0-only, see `LICENSE`. This crate stays under that license.

| File | From | Changes for BroSSH (2026-12-23) |
|---|---|---|
| `src/ports.rs` | `crates/connection/oxideterm-connection-monitor/src/port.rs` | none |
| `src/shell.rs` | `crates/connection/oxideterm-connection-monitor/src/shell.rs` | only the POSIX part |
| `src/retry.rs` | `crates/transfer/oxideterm-sftp/src/retry.rs` | the part that needs OxideTerm's own error type is left out |
| `src/speed.rs` | `crates/transfer/oxideterm-sftp/src/directory_progress.rs` | keeps only the rolling speed and the remaining time |
| `src/elevation.rs` | `crates/transfer/oxideterm-sftp/src/elevation.rs` | works on a plain russh channel and leaves the SFTP handshake to the caller |
