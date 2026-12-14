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
.\target\release\vela-cli.exe get <URL> -o C:\Downloads
.\target\release\vela-cli.exe list
.\target\release\vela-cli.exe resume 1
```

Ctrl+C pauses a download. The list and the logs are in `%LOCALAPPDATA%\Vela\cli`.

More that `get` can do: `-c 8` for a fixed number of connections, `-l 1000000` for a speed
limit, `-m <URL>` for a mirror, `--checksum <HEX>` to verify the file, and `-s` to fetch the
beginning first. These work with every command: `--bond` uses all internet connections at
once, `--smart` makes room for other programs, and `--dns cloudflare` encrypts DNS.

```powershell
.\target\release\vela-cli.exe zip <URL>
.\target\release\vela-cli.exe zip <URL> "folder/one file.txt" -o C:\Downloads
.\target\release\vela-cli.exe metalink file.meta4 -o C:\Downloads
.\target\release\vela-cli.exe refresh 1 <NEW URL>
.\target\release\vela-cli.exe interfaces
```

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

`vela-cli bench` compares connection strategies on simulated servers; results are in
[`docs/BENCHMARKS.md`](docs/BENCHMARKS.md). What has to be tested by hand is described in
[`docs/TESTING.md`](docs/TESTING.md).
