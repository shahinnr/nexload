# Nexload implementation plan

Source of truth for requirements: [`SPEC.md`](../SPEC.md). This file records how we
intend to meet it, and where we propose to deviate. Nothing here is implemented
until the milestone status table says so.

## Status

| # | Milestone | Status |
|---|-----------|--------|
| 0 | Toolchain check | Done |
| 1 | Engine core | Done (2026-12-14) |
| 2 | Engine intelligence | Done (2026-12-14), except the test with two real adapters |
| 3 | Desktop app | Done (2026-12-14), except what `TESTING.md` lists under "The desktop app" |
| 4 | Management | Done (2026-12-14), except what `TESTING.md` lists under "Management" |
| 5 | Browser integration | Done (2026-12-15), except what `TESTING.md` lists under "Browsers" |
| 6 | Media | Done (2026-12-15), except what `TESTING.md` lists under "Videos" |
| 7 | Phone companion | Postponed at the request of the owner (2026-12-15) |
| 8 | Polish and release | Done (2026-12-15), except what `TESTING.md` lists under "Release" |

## Architecture

```
 browser extension            Svelte UI
        | native messaging        | Tauri commands / events
  native-host.exe                 |
        | named pipe              |
        +------> app/src-tauri <--+
                  |         |
               media ---> engine ---> network, disk, SQLite
                            ^
                       nexload-cli (dev tool, no GUI)
```

Dependencies point towards the engine. The engine knows nothing about Tauri, the
UI language, or the browser.

### Crates

| Crate | Purpose | Arrives in |
|-------|---------|------------|
| `crates/engine` | Download engine library | M1 |
| `crates/cli` (`nexload-cli`) | Debugging and benchmarks | M1 |
| `testserver` | Fault-injecting HTTP server, as a library and a binary | M1 |
| `app/src-tauri` | Tauri backend | M3 |
| `crates/ipc` | Versioned message types | M5 |
| `crates/native-host` | Native messaging bridge | M5 |
| `crates/media` | yt-dlp, ffmpeg, HLS, DASH | M6 |

Crates are created in the milestone that needs them, not as empty placeholders.

### Engine modules

| Module | Responsibility |
|--------|----------------|
| `source` | One address of a file, which yields byte ranges: the extension point for other protocols. Checks that mirrors have the same file |
| `pool` | Chooses between mirrors, server addresses and interfaces by measured speed |
| `adaptive`, `limits`, `smart` | Number of connections, connection and speed limits, smart mode |
| `network` | Rules for interfaces, traffic counts, data caps |
| `dns` | System resolver, DNS over HTTPS, cache |
| `checksum`, `metalink`, `zip` | Verifying files, lists of mirrors, files in remote archives |
| `http` | Connecting, TLS, redirects, proxies, probing |
| `segment` | Pure segment map: split, steal, complete. No I/O, so it can be property-tested |
| `job` | Per-download coordinator: owns the segment map and assigns work to workers |
| `worker` | One connection: fetches a range and sends buffers to the writer |
| `writer` | Dedicated thread performing positioned writes; reports bytes as written |
| `store` | SQLite schema, migrations and queries, on a dedicated thread |
| `retry` | Error classification, exponential backoff with jitter |
| `filename` | `Content-Disposition`, URL and MIME naming; Windows sanitization |
| `platform` | Trait plus `windows.rs`: file allocation, free space, adapters |
| `task`, `fetch` | Downloads that consist of many pieces: the part that the engine knows, for whoever plans them |
| `engine`, `events` | Public `Engine` handle and event stream |
| `proxy` | User and system proxy settings |

### Key rules

- **One owner of state.** Each download has one coordinator task that owns its
  segment map. Workers talk to it through channels; no shared locks around segments.
- **Progress means written, not received.** Persisted progress never exceeds what
  the writer has written. Before a checkpoint is committed, the file is flushed,
  so a power loss can cause a re-download of some bytes but not silent holes.
- **Validate every range response.** Status must be 206 and `Content-Range` must
  match the request. A 200 in reply to a range request is never written at an offset.
- **Download to a temporary name** (`name.ext.nexload`) and rename when complete.

## Technical decisions

| Topic | Choice | Reason |
|-------|--------|--------|
| HTTP | `hyper` HTTP/1.1 connections over our own sockets | One worker is exactly one TCP connection. We need control over server IP, SNI, local address and Windows interface selection. The price is writing redirect and proxy handling ourselves |
| TLS | `rustls` with the `aws-lc-rs` provider and the OS certificate verifier | Honours certificates installed in Windows. `ring` was the first choice, but current `rustls` deprecates it for lacking post-quantum algorithms; `aws-lc-rs` needs no extra build tools |
| SQLite | `rusqlite`, bundled, on one thread | Small, synchronous and predictable; we do not need a pool |
| Async | `tokio` | Fixed by the spec |
| Frontend packages | `pnpm` | Already installed |

Exact dependency versions are chosen when the workspace is created and locked in
`Cargo.lock`.

## Proposed deviations and corrections

These are points where the spec is inaccurate, conflicts with itself, or hides a trap.

1. **File preallocation (3.1), affects M1.** On NTFS, extending a file and then writing
   near its end makes Windows zero-fill everything before that point. With several
   segments this can stall the first write for a long time on big files. The call
   that avoids it (`SetFileValidData`) needs a privilege normal users lack. Proposal:
   mark the file sparse, set its length, and check free space up front. The trade-off
   is that space is checked but not reserved, and fragmentation may be higher.
   **Settled in M1:** measurements in `ARCHITECTURE.md` clearly favour sparse files.
2. **60 MB idle RAM (10), affects M3.** WebView2 runs several processes of its own and
   will probably exceed this alone. Proposal: apply the budget to our own process, and
   destroy the webview while the app sits in the tray. **Measured in M3:** 14 MB private
   memory (44 MB working set) in the tray, without any WebView2 process. With the window open,
   our process has 12 to 35 MB; WebView2 adds about 190 to 330 MB in 6 processes.
3. **Cookies and resume (3.7 and 9), affects M1 and M5.** Resuming a logged-in download
   after a restart requires keeping its cookies. Proposal: store them encrypted with
   Windows DPAPI and delete them when the download completes or is removed. **Done in M5.**
4. **Alt as the bypass key (5.2), affects M5.** Alt+click already means "download this
   link" in Chrome. Proposal: keep the key configurable and choose the default after
   testing in all three browsers. **Done in M5:** Alt is the default. In Chrome and Edge it
   downloads in the browser, as always. Firefox does nothing on Alt+click, so there the
   extension repeats the click without the key.
5. **iOS Shortcut (8), affects M7.** Shortcuts cannot pin a self-signed certificate or
   sign requests the way the spec describes, and shortcut files need Apple signing to be
   imported. The fallback web page will also show a certificate warning. The transport
   for these two clients needs a separate decision before M7.
6. **System proxy (3.1), affects M1.** Static Windows proxy settings are straightforward.
   Automatic configuration scripts (PAC) need WinHTTP. **Done in M2**, without automatic
   discovery (WPAD).
7. **Adding connections one at a time (3.3), affects M2.** Reaching 16 that way takes longer
   than many downloads. **Done in M2** by doubling first and halving failed steps, see
   `ARCHITECTURE.md`.
8. **End game by percentage (3.4), affects M2.** Five percent of a large file is still a lot
   of work, and of a small one nothing. **Done in M2** with remaining time instead.
9. **Extractor (4), affects M4.** The spec names a bundled extractor or one that is fetched on
   demand. Windows 11 has one: the library behind Explorer's own archives, which reads ZIP, 7z,
   RAR and tar. **Done in M4** with it, so there is nothing to ship, license or update. On
   Windows 10, some formats may be missing; the file then stays as it is and says why.

## Milestone 1 in steps

Each step ends with passing tests.

1. Workspace, lint settings, `.gitignore`, git repository.
2. Test server: ranges, per-connection and total speed caps, disconnects, no-range mode,
   ETag change, expiring URLs, 429. Content is generated from a seed, so large files
   need no disk space.
3. Pure logic: segment map, filename handling, retry policy. Unit and property tests.
4. HTTP source: connect, TLS, redirects, proxies, probe.
5. Writer and Windows file allocation, including the measurement from deviation 1.
6. SQLite store with migrations.
7. Coordinator and workers: single stream, multiple segments, work stealing.
8. Pause, resume with `If-Range`, retries, crash recovery.
9. `nexload-cli`: add, resume, list, and a live segment view.
10. Integration tests: hash-exact output, killing the process mid-download and resuming,
    recovery from disconnects, changed file detection.

**Done when:** all tests pass, `cargo clippy --all-targets -- -D warnings` is clean, the
workspace builds in release mode, and the work is committed.

Not in M1: adaptive connection count (a fixed number is used), end-game, mirrors, speed
limits and multiple interfaces. All of these are M2. Optional checksum verification (3.7)
has no milestone in the spec; it was done in M2 as well.

## Milestone 3 in steps

1. Engine: change proxy, DNS and connection limits while running; store settings.
2. Tauri backend: windows, commands with minimal permissions, batched events.
3. Tray, global shortcut, notifications, snap layouts, encrypted proxy login.
4. Design tokens, light and dark themes, English and Persian from shared text files.
5. Main window with a virtual list, filters, search, keyboard and context menu.
6. Add dialog with archive contents; detail panel with speed graph and segment map.
7. Settings and command palette.
8. Quick add window.
9. Tests of the interface, checks in the real program, installer.

Settings only show what works. Sections for the browser and the phone come with those features.

## Milestone 4 in steps

1. Engine: queues with their order, limits and schedules; downloads that wait.
2. Engine: finding downloads of the same address or file, replacing files, folders by type.
3. Engine: statistics per day, interface and server, and the time saved by several connections.
4. App: actions after a download (scan, unpack, open) that survive the end of the program.
5. App: countdown before closing, sleeping, hibernating or shutting down.
6. App: links in text and patterns, text files, clipboard.
7. Interface: queues and categories in the sidebar, waiting downloads, history with filters,
   question about duplicates, dialog for several links, dropping links, settings, statistics.
8. Tests of the interface, checks in the real program.

Not in M4: archives in several volumes (`name.part1.rar`) are not unpacked, because their parts
are separate downloads. The window itself is the place to drop links; the spec also allows a
small floating one.

## Milestone 5 in steps

1. Shared messages (`crates/ipc`), the native host and the named pipe.
2. Engine: cookies and logins that survive a restart, encrypted, until the download is complete.
3. App: taking over downloads, asking about them one after the other, new links for old
   downloads, registration with the browsers.
4. Extension for Chrome, Edge and Firefox from one source: rules, context menu, choosing among
   the links of a page, popup.
5. Interface: settings for browsers, the small window for links from browsers, refreshing a link.
6. Installer with extension and native host.
7. Tests in real browsers with separate profiles, and of the installer.

Not in M5: the extension is not in the browsers' stores. Until then it has to be loaded by
hand, and Firefox forgets it when it is closed. Publishing it belongs to M8. The IDs that the
stores assign have to be added to `crates/ipc`, and Firefox's store asks for
`data_collection_permissions` in the manifest.

## Milestone 6 in steps

1. Engine: downloads that follow a plan, made of many files, with the same limits, routes and
   queues as all others.
2. `crates/media`: HLS and DASH playlists, joining with ffmpeg, yt-dlp for the sites it knows.
3. Component manager: install, verify and update yt-dlp, ffmpeg and Deno.
4. App: the window for choosing a quality, a settings page, playing while downloading.
5. Extension: noticing media, the button on videos, the list in the popup.
6. Tests with the real programs, in real browsers, and with playlists of real sites.

Not in M6: whole playlists and channels, live broadcasts, and copy-protected videos. The last
will never be supported.

## Milestone 8 in steps

1. Ten languages, in the app and in the extension.
2. Themes: colours, and a window of glass.
3. Introduction at the first start; starting with Windows.
4. Signed updates, and a script that builds a release.
5. Performance, accessibility and error messages.
6. Portable version, installer, user guide and README.

Languages and themes go beyond the spec, at the request of the owner.

## Later milestones

Scope follows section 12 of the spec. Each gets a step list like the one above when it
starts, informed by what the previous milestone taught us.

| Milestone | Main risk | How we reduce it |
|-----------|-----------|------------------|
| M2 | Adaptive control reacting to noise | Deterministic simulations, then benchmarks on the test server |
| M2 | Source binding not routing through the chosen adapter | Early experiment on Windows with two real links |
| M5 | Interception differs between Chrome and Firefox | Thin per-browser adapters, tested in real browsers |
| M6 | yt-dlp changes often | Treat it as an updatable external tool with tolerant parsing |
| M7 | Phone trust model | Settle deviation 5 first; needs JDK 17+, Android SDK and NDK |

## Toolchain (checked 2026-12-14)

| Tool | State | Needed from |
|------|-------|-------------|
| Rust 1.100.1 (rustup, MSVC target) | Installed | M1 |
| Microsoft C++ Build Tools 2022 and Windows SDK 10.0.26100 | Installed | M1 |
| Git 2.51.0 | Installed | M1 |
| Node.js 24.11.0 | Installed | M3 |
| pnpm | Installed | M3 |
| WebView2 158.0.4370.61 | Installed | M3 |
| Android SDK and NDK | Not found on PATH | M7 |
