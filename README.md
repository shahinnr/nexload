# Nexload

A download manager for Windows that is fast, calm to look at, and careful with your files.

- Finds the best number of connections for each server, and continues after any interruption.
- Uses several internet connections at once, and makes room for other programs.
- Takes over downloads and videos from Chrome, Edge and Firefox.
- Queues, schedules, categories, checksums, single files out of remote ZIP archives.
- Light, dark, ten colours, and a glass look. Ten languages, including right-to-left.
- No account, no advertising, nothing collected.

The [user guide](docs/USER_GUIDE.md) explains how to use it. The rest of this page is for
building it. See [`SPEC.md`](SPEC.md) for the goal, [`docs/PLAN.md`](docs/PLAN.md) for progress
(the phone companion is postponed) and [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for how it
works.

## Requirements

- Windows 10 version 2004 or later, 64-bit
- Rust (stable) with the MSVC toolchain
- Microsoft C++ Build Tools with the Windows SDK
- Node.js 24 and pnpm, for the desktop app

## The desktop app

```powershell
cd app
pnpm install
pnpm tauri dev
```

`pnpm tauri build` makes `target\release\nexload.exe` and an installer in
`target\release\bundle\nsis`. For a release, see [below](#releases).

Closing the window leaves the program running next to the clock. Its data is in
`%LOCALAPPDATA%\Nexload`; the environment variable `NEXLOAD_DATA_DIR` selects another folder, for
trying things out without touching your own list.

To work on the design without the Rust part, run `pnpm dev` and open
<http://localhost:1420>. It shows made-up downloads; add `?fa`, `?dark`, `?many`, `?empty`,
`?quick`, `?quick&handoff`, `?media`, `?media=missing`, `?media=failed`, `?countdown`,
`?welcome`, `?update`, `?lang=de`, `?color=teal`, `?tint` or `?glass=80` to the address.

## The browser extension

It is not in the browsers' stores yet, so it has to be loaded once; *Settings*, *Browser* in Nexload
shows how. Firefox accepts it only until it is closed. [`store/README.md`](store/README.md) tells how
to bring it into the stores, after which *Connect* opens the extension's page there.

It works with Chrome, Edge and Firefox. Brave, Opera and Vivaldi are prepared but not tested.

To build the extension alone, run `pnpm install` and `pnpm build` in `extension`; the result is
in `extension\dist`. `pnpm tauri build` does both. A program that was not installed
registers itself with the browsers when it starts, unless `NEXLOAD_DATA_DIR` is set. Then
`nexload.exe --register-browsers` does it, and `--unregister-browsers` undoes it.

## The command line tool

```powershell
cargo build --release
.\target\release\nexload-cli.exe probe <URL>
.\target\release\nexload-cli.exe get <URL> -o C:\Downloads
.\target\release\nexload-cli.exe list
.\target\release\nexload-cli.exe resume 1
```

Ctrl+C pauses a download. The list and the logs are in `%LOCALAPPDATA%\Nexload\cli`.

More that `get` can do: `-c 8` for a fixed number of connections, `-l 1000000` for a speed
limit, `-m <URL>` for a mirror, `--checksum <HEX>` to verify the file, and `-s` to fetch the
beginning first. These work with every command: `--bond` uses all internet connections at
once, `--smart` makes room for other programs, and `--dns cloudflare` encrypts DNS.

```powershell
.\target\release\nexload-cli.exe zip <URL>
.\target\release\nexload-cli.exe zip <URL> "folder/one file.txt" -o C:\Downloads
.\target\release\nexload-cli.exe metalink file.meta4 -o C:\Downloads
.\target\release\nexload-cli.exe refresh 1 <NEW URL>
.\target\release\nexload-cli.exe interfaces
```

To try a server with a limited speed per connection, start the test server in one terminal:

```powershell
.\target\release\nexload-testserver.exe 8099
```

and compare one connection with eight in another:

```powershell
.\target\release\nexload-cli.exe get "http://127.0.0.1:8099/file/100000000?conn_bps=4000000" -n one.bin -c 1
.\target\release\nexload-cli.exe get "http://127.0.0.1:8099/file/100000000?conn_bps=4000000" -n eight.bin -c 8
```

## Development

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --check
```

In `app` and in `extension`:

```powershell
pnpm check
pnpm test
```

`nexload-cli bench` compares connection strategies on simulated servers; results are in
[`docs/BENCHMARKS.md`](docs/BENCHMARKS.md). What has to be tested by hand is described in
[`docs/TESTING.md`](docs/TESTING.md).

## Releases

```powershell
powershell -ExecutionPolicy Bypass -File scripts\release.ps1
```

makes the installer and the portable zip in `target\release\bundle\nexload`. The version is in
[`Cargo.toml`](Cargo.toml).

### Updates

Copies made as above do not look for updates. To make ones that do:

1. Once, create a pair of keys **outside of this folder**, and choose a password:

   ```powershell
   cd app; pnpm tauri signer generate -w $HOME\nexload-update.key
   ```

   Keep the private key and its password safe, with a copy. Whoever has them can install anything
   on the computers of your users. If you lose them, existing copies can never be updated again.

2. Build with the address where the files will be, which has to start with `https://`:

   ```powershell
   $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = '<password>'
   .\scripts\release.ps1 -UpdateUrl https://example.com/nexload -KeyFile $HOME\nexload-update.key -Notes 'What is new'
   ```

3. Put the files from `target\release\bundle\nexload` there. `latest.json` comes last, because that
   is where Nexload looks once a day.

For GitHub, use `https://github.com/<owner>/<repository>/releases/latest/download` as the address
and attach the files to a release. The repository has to be public.

### The warning of Windows

Installers without a code signing certificate make Windows SmartScreen say "Windows protected
your PC". The key for updates above does not change that. To sign the installer:

1. Get a certificate for code signing, for example from Azure Artifact Signing (formerly Trusted
   Signing) or from a certificate authority. The prices and who can get one differ.
2. Tell Tauri how to sign, in a file outside of this repository, for example for a certificate in
   the store of Windows:

   ```json
   { "bundle": { "windows": {
     "certificateThumbprint": "<thumbprint>",
     "digestAlgorithm": "sha256",
     "timestampUrl": "http://timestamp.digicert.com"
   } } }
   ```

   Other ways use `signCommand`, see
   [Tauri's guide](https://v2.tauri.app/distribute/sign/windows/).
3. Add `-Config <that file>` to the command above.

Even then, the warning only goes away when enough people have used the program.
