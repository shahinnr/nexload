# Build "Nexload" — a next-generation download manager for Windows

You are building a complete, production-quality desktop download manager for Windows. The goal is not to clone IDM but to beat it clearly: faster in practice on throttled and unstable networks, more reliable, and far more pleasant to use. "Nexload" is the name (it was called "Vela" until milestone 8); keep it in one constant.

Read this whole document before writing any code. Then produce a short implementation plan (architecture, crates, milestones) in `docs/PLAN.md`, and start Milestone 1. Work milestone by milestone. At the end of each milestone: all tests pass, `cargo clippy -- -D warnings` is clean, the app builds, and you commit with a clear message. If something in this spec is technically wrong or there is a clearly better approach, say so and explain before deviating.

---

## 1. Tech stack (fixed decisions)

- **Core language:** Rust (stable, latest edition), async with `tokio`.
- **Desktop shell:** Tauri 2.x.
- **Frontend:** Svelte 5 + TypeScript + Vite + Tailwind CSS. No heavy UI kits; build our own small component set.
- **HTTP:** `reqwest` (rustls) or `hyper` directly where finer control is needed (per-connection control, local address binding, HTTP/1.1 forcing).
- **Persistence:** SQLite (`sqlx` or `rusqlite`) for downloads, segments, settings, history.
- **Logging:** `tracing` with rotating file logs in the app data folder.
- **Browser extension:** Manifest V3, TypeScript, one codebase built for Chrome, Edge and Firefox.
- **Media:** `yt-dlp`, `ffmpeg` and `deno` as external components (see section 7).
- **Target:** Windows 10/11 x64 first. Keep platform-specific code behind traits/modules (`platform/windows.rs`) so macOS and Linux can be added later without touching the engine.

## 2. Repository structure

A Cargo workspace plus frontend and extension folders:

```
/crates
  /engine          # Pure Rust library: the download engine. NO Tauri dependency.
  /media           # yt-dlp / ffmpeg / HLS / DASH integration
  /native-host     # Tiny exe launched by the browser via Native Messaging
  /ipc             # Shared message types (serde) between app, host, extension
/app
  /src-tauri       # Tauri backend: wires engine + media to the UI, tray, settings
  /src             # Svelte frontend
/extension         # MV3 browser extension (Chrome/Edge/Firefox builds)
/testserver        # Local HTTP test server used by integration tests and benchmarks
/docs              # PLAN.md, ARCHITECTURE.md, decisions
```

The engine must be fully usable and testable from a CLI or tests without the GUI. Include a small dev CLI (`nexload-cli`) on top of the engine for debugging and benchmarks.

## 3. Download engine (the heart — highest priority)

### 3.1 Basics
- HTTP/HTTPS (and FTP later; design for it, don't build it in v1).
- Follow redirects; parse filename from `Content-Disposition` (including RFC 5987 `filename*`), then URL, then MIME type. Sanitize filenames for Windows (reserved names, illegal chars, length).
- Detect `Accept-Ranges` / probe with a `Range: bytes=0-0` request. If ranges are unsupported, fall back cleanly to single-stream download (and say so in the UI).
- Forward cookies, `Referer`, `User-Agent` and auth headers received from the browser, so logged-in downloads work exactly as in the browser.
- System proxy support plus manual HTTP/SOCKS5 proxy setting.
- Check free disk space before starting; preallocate the file to its final size to avoid fragmentation and fail early.
- Write segments with positioned writes (Windows `seek_write`) from a dedicated writer; buffer in memory and flush in chunks (e.g. 1–4 MB) so disk I/O never becomes the bottleneck.

### 3.2 Multi-connection with dynamic segmentation
- Split the file into segments, each downloaded on its own TCP connection.
- **Force separate connections:** with HTTP/2, multiple ranges would share one TCP connection and gain nothing. Use HTTP/1.1 per segment connection (or separate clients) so parallelism is real.
- **Work stealing:** when a connection finishes its segment, it takes the largest remaining segment and splits it in half (the remaining half goes to the free connection). No connection is ever idle while work remains.
- **Slow-connection replacement:** track per-connection throughput; if a connection stays well below the median (e.g. < 30% for several seconds), close it and reassign its range.

### 3.3 Adaptive connection count (key differentiator vs IDM's fixed number)
- Start with a small number (e.g. 4). Every few seconds, add one connection and measure total throughput over a short window.
- Keep adding while each added connection improves total throughput by more than a threshold (e.g. 5%). Stop when gains flatten. Remove connections if throughput drops.
- Back off immediately (multiplicative decrease) on HTTP 429/503, connection resets, or many errors — the server is pushing back.
- Hard cap per host (configurable, default 16, max 32), and remember the best connection count per host in SQLite to start smarter next time.
- Global limit on total connections across all downloads.

### 3.4 End-game mode
- When the remaining bytes are small (e.g. last 3–5% or only a few segments left), duplicate remaining segments onto the fastest idle connections. Whichever copy finishes first wins; cancel the others. Removes the "stuck at 99%" problem.

### 3.5 Multiple sources (mirrors)
- A download can have several URLs (user-added mirrors, Metalink files, or alternative URLs). Different segments can come from different sources simultaneously.
- Verify sources are the same file (same size + ETag/Last-Modified where available; if a checksum is known, verify at the end). Drop a source that disagrees.

### 3.6 Multiple network interfaces (bonding)
- List the machine's active network adapters (Wi-Fi, Ethernet, USB tethered phone, etc.).
- Optional setting "Use multiple connections to the internet": bind each segment connection to a specific local adapter address so traffic flows over several internet links at once and throughput adds up.
- Balance segments between interfaces according to their measured speed. If one link drops, its segments move to the others.
- Some servers tie a download URL or session to the client's IP address (signed URLs, some file hosts, video CDNs such as YouTube's). Requests from a second interface have a different public IP and may get 403. Detect this per host: if requests over the extra interface are rejected while the main one works, fall back to the main interface for that download, remember it per host, and tell the user in the detail panel. Also handle VPNs sensibly (a VPN adapter counts as one route; don't mix VPN and non-VPN unless the user explicitly allows it).
- Write an integration test or manual test guide for this; verify on Windows that binding the source address really routes through that adapter.

### 3.7 Resume and robustness
- Persist download state and every segment's progress to SQLite periodically (e.g. every 1–2 s) and on pause/exit, so a crash, power loss or reboot loses at most a few seconds of data.
- On resume, validate with `If-Range` using ETag/Last-Modified. If the file changed on the server, warn the user instead of silently corrupting it.
- Automatic retries with exponential backoff and jitter; survive network drops by waiting for connectivity and resuming automatically.
- **Refresh expired links:** many download URLs are temporary (signed URLs). When a URL returns 403/410 mid-download, mark the download "Link expired" and let the user refresh it: the extension captures the next download of the same file from the browser and attaches the new URL to the existing download, which continues where it stopped.
- Optional checksum verification (MD5/SHA-1/SHA-256) entered by the user or detected from the page.

### 3.8 Speed control
- Global and per-download speed limits using a token bucket, adjustable live without restarting the download.
- "Smart mode" option: lower our usage automatically when the user is doing other network-heavy things (detect via total adapter throughput vs our throughput). Optional, off by default.

### 3.9 Spreading connections across a site's server IPs
- Large sites and CDNs usually return several A/AAAA records for one hostname. Resolve all of them and spread segment connections across the different server IPs (keeping the correct Host header and TLS SNI), so per-server limits stop being the bottleneck.
- Measure latency and throughput per server IP; prefer the fastest, drop bad ones. Verify every IP serves the same file (size + ETag/Last-Modified).
- Support IPv4 and IPv6 (Happy Eyeballs), and remember good IPs per host for a short time.

### 3.10 DNS
- Use the system resolver by default. Optional encrypted DNS (DNS-over-HTTPS) with selectable providers or a custom URL, for networks where DNS is slow or tampered with. Cache results respecting TTL.

### 3.11 Sequential mode and play-while-downloading
- For video/audio files, an optional sequential mode prioritizes the beginning of the file (while still using multiple connections for the next pieces in order), so the file can be opened in a media player before it finishes.
- For MP4 files whose index (`moov` atom) is at the end, fetch the end early too so playback works.
- "Play" button in the UI becomes available once enough data is buffered.

### 3.12 Partial download from remote ZIP files
- For `.zip` URLs on servers that support ranges: fetch only the end of the file first, read the central directory (including ZIP64), and show the archive's file list before downloading anything.
- The user can select only the files they need; the engine fetches just those byte ranges and extracts them (store and deflate methods; show a clear message for unsupported methods or encrypted archives, and offer a full download instead).

### 3.13 Data caps and metered connections
- Per-interface data caps (per session, per day, per month), e.g. "use at most 2 GB from my phone's connection". When a cap is reached, stop using that interface and continue on the others (or pause, if none is left).
- Detect metered connections through the Windows network cost API (WinRT `NetworkInformation` / `ConnectionCost`) and apply the user's rule for them (avoid, limit, or treat as normal).
- Count bytes per interface accurately and show remaining allowance in the UI.

### 3.14 Engine API
- The engine exposes an async API (add, start, pause, resume, cancel, set limits, set connections, add mirror) and an event stream (progress, state changes, errors). Progress events to the UI are throttled (about 10 per second per download) to keep the UI smooth.

## 4. Download management features (IDM parity and better)

- Queue with max concurrent downloads; multiple named queues.
- Scheduler: start/stop queues at given times; after completion optionally sleep, hibernate, shut down, or close the app.
- Categories with automatic folders by file type (Compressed, Documents, Music, Video, Programs, Other), user-editable rules.
- Clipboard monitoring: when a downloadable link is copied, offer to download it (off by default, toggle in settings).
- Batch download: import a list of URLs from a file or text box; pattern URLs like `file[001-100].zip`.
- Duplicate detection: if the same URL or file already exists, ask (rename / overwrite / resume / skip).
- Drag-and-drop links onto the window or a small floating drop target.
- Optional post-download actions: open file, open folder, scan with Windows Defender (`MpCmdRun.exe`), run checksum, auto-extract archives (zip, 7z, rar via a bundled or on-demand extractor) into a folder, optionally deleting the archive afterwards.
- History with search and filters; clear completed.
- Import from IDM is a nice-to-have later, not v1.

## 5. Browser integration (must feel exactly like IDM, but cleaner)

### 5.1 Architecture
- MV3 extension ↔ **Native Messaging** ↔ `native-host.exe` ↔ the running app via a Windows **named pipe** (`\\.\pipe\nexload-<user>`). If the app is not running, the native host starts it and retries.
- The installer registers the native messaging host for Chrome, Edge and Firefox (registry keys under HKCU and the host manifest JSON), restricted to our extension IDs.
- Validate and version every message (shared types in `/crates/ipc`). Reject unknown senders and malformed messages.

### 5.2 Download interception
- Intercept browser downloads that match user rules (file types, minimum size, excluded sites), cancel the browser download and hand it to the app with URL, final URL, cookies, referer, user agent and suggested filename.
- Holding a modifier key (e.g. Alt) while clicking bypasses interception. A toolbar toggle pauses interception.
- Context menu items: "Download with Nexload", "Download all links with Nexload" (shows a picker with filters by type).

### 5.3 Media detection ("Download this video")
- Detect media on pages: `<video>`/`<audio>` elements and network requests for media (mp4, webm, m3u8 HLS playlists, mpd DASH manifests, audio files) via `webRequest` observation.
- Show a small, elegant floating button near the playing video (not ugly, auto-hides, positioned so it never covers player controls badly). Clicking it opens a quality picker (resolution, format, audio-only, subtitles).
- For sites supported by yt-dlp, send the page URL to the app and let yt-dlp resolve formats; for generic sites, use the detected HLS/DASH/direct URLs.
- Toolbar popup lists media detected on the current tab.

## 6. User interface and experience

### 6.1 Design direction
- Minimal, modern, professional. Think of the polish of apps like Linear, Raycast or Arc: calm, lots of whitespace, clear typography, subtle motion. Not a 2005-style toolbar with 15 icons.
- Light, dark and "follow system" themes; Windows 11 Mica/acrylic background where supported, with a solid fallback.
- Custom title bar consistent with Windows 11 (snap layouts still working).
- Languages: English and Persian, switchable in settings, with full right-to-left layout for Persian. Use an i18n system from day one (no hard-coded strings). Use a font with good Persian support (e.g. Vazirmatn) bundled locally.
- Smooth: 60 fps lists even with thousands of entries (virtualized list), no layout jumps.
- Keyboard shortcuts for everything common; accessible (focus states, screen reader labels, sufficient contrast).

### 6.2 Main screens
- **Main window:** left sidebar (All, Active, Queued, Completed, Failed, categories, queues); main list with filename, size, progress bar, speed, ETA, status; search box; minimal top actions (Add URL, Start/Pause all, Settings).
- **Download detail panel:** live speed graph (sparkline), number of active connections and per-interface split, a beautiful segment map showing each connection's progress (IDM-like idea, but clearer), source URLs/mirrors, log of events, checksum.
- **Add download dialog:** paste URL, auto-detects name/size/type before starting, choose folder/category/queue, start now or later, optional mirrors and checksum.
- **Media quality picker:** clean list of available qualities with size estimates.
- **Settings:** General, Connections (adaptive on/off, max per host, global max), Network (proxy, multiple interfaces), Speed limits, Browser integration (rules, file types, min size, excluded sites), Scheduler, Appearance, Language, Media components (versions, update button), Advanced.
- **Command palette (Ctrl+K):** search downloads and run any action (add URL, pause all, change speed limit, open settings, switch theme) from the keyboard.
- **Global hotkey:** a system-wide shortcut (configurable, e.g. Ctrl+Shift+D) that takes the URL from the clipboard and opens a compact quick-add window, even when the app is in the tray.
- **Statistics screen:** downloaded volume per day/week/month, share of each network interface, average and peak speeds, top hosts, time saved compared with a single connection (estimated from measured per-connection speeds). Charts must match the app's design and work in both themes.
- **System tray:** icon with total speed tooltip, quick menu (pause all, open, limit speed presets, exit). Closing the window minimizes to tray (configurable).
- **Notifications:** native Windows toasts on completion/failure with "Open" and "Open folder" actions.
- First-run experience: short, skippable onboarding that installs the browser extension (opens the store/extension page) and picks the default download folder.

### 6.3 Error UX
- Every error shown in plain language with a suggested action ("The link expired — click Refresh and start the download again in your browser"). Technical details hidden behind "Details".

## 7. Media components (yt-dlp, ffmpeg, deno)

- yt-dlp now needs an external JavaScript runtime (Deno recommended) for full YouTube support; ffmpeg is needed to merge separate video/audio streams and convert formats.
- **Do not bundle these in the installer** (they are large and change often). Build a "component manager": on first use of media features, download the official binaries from their official release pages, verify checksums, store them in the app data folder, and show their versions in settings. Check for yt-dlp updates periodically (YouTube changes frequently), with one-click update.
- Run them as child processes; parse yt-dlp's JSON output (`-J`) for formats and its progress output for the UI. Point yt-dlp to our Deno and ffmpeg paths explicitly.
- For our own HLS/DASH downloads (non-yt-dlp sites), download playlist segments in parallel with the same engine, then remux with ffmpeg.
- **Do not implement any DRM circumvention.** If content is DRM-protected, show a clear message that it cannot be downloaded.

## 8. Phone companion: send links from the phone to the PC

- Goal: on the phone, the user taps "Share" on any link (browser, Telegram, YouTube app, etc.) and the download starts on the PC.
- Pairing: the desktop app shows a QR code containing its local network address, port, a one-time pairing secret and the certificate fingerprint. The phone scans it once; after that, requests are authenticated with a per-device key. Paired devices are listed in settings and can be revoked.
- Transport: the app runs a small server on the local network only (off until the user enables pairing; Windows firewall prompt explained in the UI). Use TLS with a self-signed certificate pinned through the QR fingerprint; every request is signed and rate-limited. Never expose it beyond the LAN in v1.
- **Android:** a small companion app built with Tauri 2's Android support (reuse the Svelte design system), registered as a share target for links and text. It also shows the PC's current downloads, progress, and lets the user pause/resume them.
- **iOS:** generate an Apple Shortcut (downloadable from the pairing screen) that appears in the iOS share sheet and sends the link to the PC.
- **Fallback for any phone:** a small web page served by the desktop app where a link can be pasted.
- Design it so a relay for "phone not on the same network" can be added later, but do not build it now.

## 9. Security and privacy

- No telemetry. Everything stays local.
- Tauri capabilities/permissions locked down to the minimum the frontend needs.
- Only accept native messages from our extension IDs; validate all inputs; never execute anything received from a web page.
- Cookies received from the browser are used only for the matching download and not stored longer than needed.
- Downloaded files get the Windows "Mark of the Web" (Zone.Identifier) like browsers do.

## 10. Testing and performance

- Unit tests for segmentation, work stealing, adaptive controller, token bucket, filename sanitization, resume validation, ZIP central directory parsing, data-cap accounting.
- `/testserver`: a local HTTP server that can simulate per-connection speed caps, total bandwidth caps, random disconnects, no-Range servers, changing files (ETag change), expiring URLs (403 after N seconds), slow-start, 429 responses, mirrors, several server IPs for one hostname (listen on multiple loopback addresses with a test resolver), and large ZIP files for partial extraction.
- Integration tests run the engine against the test server: verify byte-exact files (hash), correct resume after killing the process, recovery from disconnects.
- Benchmarks (`nexload-cli bench`): compare single-connection vs fixed-N vs adaptive on the simulated scenarios and print a table. Keep results in `docs/BENCHMARKS.md`.
- Performance budgets: idle RAM under ~60 MB for the app, engine CPU under a few percent at 1 Gbps on a normal PC, UI stays responsive with 5,000 history entries.

## 11. Packaging and distribution

- Tauri bundler: NSIS installer (per-user install, no admin needed) plus a portable zip.
- Installer registers native messaging hosts and offers optional autostart with Windows. No Explorer context-menu integration is needed.
- App auto-update using the Tauri updater plugin (signed updates); can be wired to GitHub Releases later.
- Note in README that unsigned builds trigger Windows SmartScreen; document how to code-sign later.

## 12. Milestones

1. **Engine core:** workspace setup, single and multi-segment download, dynamic segmentation, positioned writes, SQLite persistence, resume, retries, test server, tests, `nexload-cli`.
2. **Engine intelligence:** adaptive connection count, slow-connection replacement, end-game mode, speed limits, mirrors, multiple network interfaces, spreading across server IPs, DNS-over-HTTPS, data caps and metered detection, expired-link handling, sequential mode, remote ZIP partial download, benchmarks.
3. **Desktop app:** Tauri shell, design system and themes, main window, add dialog, detail panel with segment map and speed graph, settings, i18n (English/Persian with RTL), command palette, global hotkey quick-add, tray, notifications.
4. **Management:** queues, scheduler, categories, clipboard monitor, batch download, duplicates, post-download actions including auto-extract, history, statistics screen.
5. **Browser integration:** MV3 extension, native host, named pipe, installer registration, interception rules, context menus, link refresh flow.
6. **Media:** component manager (yt-dlp, ffmpeg, deno), floating video button, quality picker, HLS/DASH via engine + ffmpeg, play-while-downloading.
7. **Phone companion:** pairing with QR, LAN server, Android companion app (Tauri), iOS Shortcut, fallback web page.
8. **Polish and release:** performance pass, accessibility pass, error messages, onboarding, installer, updater, README and user guide.

After each milestone, give a short report: what works, how to try it (exact commands), known limitations, and what's next.

## 13. Out of scope for now

Do not build these. Only keep the architecture open so they can be added later without rewrites (e.g. the engine's "source" abstraction should allow other protocols):
- BitTorrent / magnet links
- aria2-compatible RPC or any other external control API
- FTP
- Relay for the phone companion outside the local network
- Importing from IDM

## 14. Working rules

- Before Milestone 1, check which tools are installed on my machine (Rust toolchain, Microsoft C++ Build Tools, WebView2, Node.js and a package manager) and tell me exactly what to install for anything missing.
- Write your plans and milestone reports to me in Persian; keep code, comments, commit messages and docs in English.
- Prefer clarity and correctness over cleverness; document non-obvious decisions in `docs/ARCHITECTURE.md`.
- Keep the engine free of UI and platform assumptions.
- Never silently drop errors; every failure must reach the log and, if user-relevant, the UI.
- Ask me before adding heavy dependencies or changing a fixed decision in section 1.
