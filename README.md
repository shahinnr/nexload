# Vela

A download manager for Windows. Work in progress: the download engine and a command line
tool exist, the desktop app does not yet. See [`SPEC.md`](SPEC.md) for the goal,
[`docs/PLAN.md`](docs/PLAN.md) for progress and
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for how it works.

## Requirements

- Windows 10 version 2004 or later, 64-bit
- Rust (stable) with the MSVC toolchain
- Microsoft C++ Build Tools with the Windows SDK

## Try it

```powershell
cargo build --release
.\target\release\vela-cli.exe probe <URL>
.\target\release\vela-cli.exe get <URL> -o C:\Downloads -c 8
.\target\release\vela-cli.exe list
.\target\release\vela-cli.exe resume 1
```

Ctrl+C pauses a download. The list and the logs are in `%LOCALAPPDATA%\Vela\cli`.

To try a server with a limited speed per connection, start the test server in one terminal:

```powershell
.\target\release\vela-testserver.exe 8099
```

and compare one connection with eight in another:

```powershell
.\target\release\vela-cli.exe get "http://127.0.0.1:8099/file/100000000?conn_bps=4000000" -n one.bin -c 1
.\target\release\vela-cli.exe get "http://127.0.0.1:8099/file/100000000?conn_bps=4000000" -n eight.bin -c 8
```

## Development

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
```
