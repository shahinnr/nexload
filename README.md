# Vela

A download manager for Windows. Work in progress: the download engine, the desktop app with
queues and schedules, a browser extension, videos and a command line tool exist; the phone is
still to come. See [`SPEC.md`](SPEC.md) for the goal,
[`docs/PLAN.md`](docs/PLAN.md) for progress and
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for how it works.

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

`pnpm tauri build` makes `target\release\vela.exe` and an installer in
`target\release\bundle\nsis`. The installer is not signed yet, so Windows warns about it.

| Keys | Action |
|------|--------|
| Ctrl+Shift+D, in any program | Add the link in the clipboard (can be changed) |
| Ctrl+N or Ctrl+V | Add a link |
| Ctrl+K | Commands and downloads |
| Ctrl+F | Search |
| Ctrl+, | Settings |
| Space, Enter, Delete | Pause or resume, open or show details, remove |

Links can also be dropped onto the window. *Add several links* takes any text or text file with
links in it, and patterns such as `https://example.com/file[001-100].zip`.

Closing the window leaves the program running next to the clock. Its data is in
`%LOCALAPPDATA%\Vela`; the environment variable `VELA_DATA_DIR` selects another folder, for
trying things out without touching your own list.

To work on the design without the Rust part, run `pnpm dev` and open
<http://localhost:1420>. It shows made-up downloads; add `?fa`, `?dark`, `?many`, `?empty`,
`?quick`, `?quick&handoff`, `?media`, `?media=missing`, `?media=failed` or `?countdown` to the
address.

## Videos

Move the mouse over a video in the browser and click *Download*, or choose one in the popup of the
extension. Without the extension, add the address of the page as a link and choose *Look for
videos*. Vela then lists the qualities, sound only, and subtitles.

The first time, Vela asks to download three free programs (about 100 MB): yt-dlp, ffmpeg and Deno.
Their versions and updates are in the settings under *Video*. If a site stops working, an update
of yt-dlp usually helps.

Copy-protected videos and live broadcasts cannot be downloaded. Some sites, and at times YouTube,
only work if you are signed in there in your browser; use the button of the extension then.

## The browser extension

It passes downloads from Chrome, Edge and Firefox to Vela, with the cookies they need. The
installer brings it along. It is not in the browsers' stores yet, so it has to be loaded once:
in Vela, open *Settings*, *Browser*, choose the browser and follow the steps there. Firefox
accepts it only until it is closed.

- Click a link as usual: Vela asks where to put the file. Hold Alt to leave it to the browser.
- Right-click a link, or the page for all of its links.
- The button in the toolbar turns it off, for one site or everywhere.
- If a link has expired, choose *Refresh link* in Vela and click the download on the page again.

**Other download managers** such as IDM also catch downloads, some of them before the browser
itself sees them. Then neither the browser nor Vela gets the file. Turn off their browser
integration to use Vela.

To build the extension alone, run `pnpm install` and `pnpm build` in `extension`; the result is
in `extension\dist`. `pnpm tauri build` does both. A program that was not installed
registers itself with the browsers when it starts, unless `VELA_DATA_DIR` is set. Then
`vela.exe --register-browsers` does it, and `--unregister-browsers` undoes it.

## The command line tool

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

In `app` and in `extension`:

```powershell
pnpm check
pnpm test
```

`vela-cli bench` compares connection strategies on simulated servers; results are in
[`docs/BENCHMARKS.md`](docs/BENCHMARKS.md). What has to be tested by hand is described in
[`docs/TESTING.md`](docs/TESTING.md).
