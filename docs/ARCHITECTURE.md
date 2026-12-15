# Architecture

How the code works today, and why. For what is planned, see [`PLAN.md`](PLAN.md).

## Life of a download

```
Engine::start
  └─ Job                      one task per active download (job.rs)
       1. probe               GET with "Range: bytes=0-0": size, ranges, name, ETag
       2. prepare             check space, claim a name, open or continue the .nexload file
       3. Coordinator         owns the segment map until every byte is written
            ├─ Worker × N     one TCP connection, one segment each (worker.rs)
            └─ writer         one blocking thread doing positioned writes (writer.rs)
       4. finish              mark as downloaded, rename to the final name
```

Workers send buffers to the writer. The writer reports to the coordinator. Nobody else
touches the segment map, so it needs no locks.

## Rules that protect the data

1. **Progress means written.** A byte counts only after the writer confirmed it.
2. **Sync before saving.** A checkpoint takes a snapshot, flushes the file, and only then
   stores the snapshot in SQLite. A power loss can repeat work but cannot leave a hole
   that is recorded as done.
3. **Order is guaranteed by the queue.** A worker's "done" message travels through the
   writer's queue. When the coordinator sees it, all of that worker's writes are counted.
4. **Every response is checked** (`http::check_response`): status, `Content-Range`, total
   size, and ETag or modification date. Requests carry `If-Range`. A file that changed on
   the server stops the download with `RemoteChanged`; it is never mixed.
5. **Names are claimed, not guessed.** The temporary file is created with "create new",
   and the final rename refuses to replace an existing file.

## Segments and work stealing

`SegmentMap` is pure bookkeeping and is tested with random schedules. A free connection
takes an unassigned segment, or else the second half of the largest remaining one.

The victim is not interrupted. Its end is an atomic number that moves down, and it reads
that number for every chunk. If it reads just before the change, it may write a few bytes
that the thief writes too. Both write identical data, so this is harmless and is not
counted twice.

A connection whose segment was cut short must be closed, because unread data would still
arrive on it. A connection that reads its response to the end is reused.

## How many connections

`adaptive.rs` measures the total speed, adds connections, and measures again. A step stays
only if each added connection brought at least 5 percent, or half of what perfect scaling
would give if that is less. The result is stored per host for 30 days.

The spec suggests adding one connection at a time. We start by doubling (4, 8, 16) instead:
a step needs about 2 seconds of measuring, so going from 4 to 16 one by one would take 24
seconds, longer than many downloads. A step that does not pay off is undone and tried again
at half the size, so the result is as fine-grained.

Any 429, 503, refusal or repeated reset counts as push-back: the number drops at once and
is left alone for 30 seconds. This is deliberately cautious. On a server that cuts
connections for other reasons, a high fixed number is faster, see
[`BENCHMARKS.md`](BENCHMARKS.md).

**Slow connections.** A connection below 30 percent of the median for 3 seconds is replaced,
judged only from its third second on. It is compared only with connections that go the same
way (same address of the file, same network interface), since a phone is naturally slower
than fibre. If replacing does not help, it happens less and less often.

**End game.** The spec triggers on the last few percent of the file. We trigger on time:
when a connection has nothing left to divide, it fetches a second copy of a segment whose
own connection needs more than a second to finish. The first copy to finish stops the other.

**Speed limits** are token buckets: one per download, one for everything, one for smart mode
and one per metered interface. Received data passes them in pieces of 16 KB *before* it is
recorded. Recording a whole read first, which can be 400 KB, made slow downloads jump.

## Queues and schedules

Every download belongs to one queue. Starting one in the app only says that it may run: its
state becomes `waiting`, and `serve_queues` starts the first waiting downloads whenever there is
room. "Start now" passes the queue by. The command line tool never calls `run_queues`, so for it
nothing waits.

- **A queue runs or is stopped.** Stopping it makes its active downloads wait again, at their
  old places. The order is a number per download, so moving one changes one row.
- **A schedule only reacts to its next time.** The engine remembers when it last decided about
  a queue (`decided_at`) and follows the latest start or stop after that. So a queue that the
  user starts by hand keeps running until its next planned time, and a start that was missed
  because the computer was off is made up for as long as the stop has not passed either.
- **After a crash**, downloads that were active come first again, as far as their queue allows.
- **"When done" is only reported by the engine** (`QueueFinished`). The app acts on it once no
  other queue has work left and the last file is scanned and unpacked. It counts down for a
  minute in a window that can stop it, and looks again before it acts. Without a schedule the
  choice applies once, because nobody wants the computer to shut down again next week.

## Statistics

The engine counts bytes per day, interface and server, and for each day how long data arrived,
the fastest second, and the time saved. Nothing of this leaves the computer. Servers are
counted without dates, so the list of servers does not say when something was downloaded.

The time saved compares with a single connection as fast as the fastest one at that moment.
For ten connections with 1 MB/s each, every second saves nine. This errs on the low side for
servers that limit each connection, and says nothing if one connection is already enough,
because the others are then slower.

## Where data comes from

A connection follows a path: an address of the file (`source.rs`), one of the servers
behind that address, and a network interface. Each of the three choices is a `Pool`
(`pool.rs`), which tries every entry once and then shares out connections by measured
speed. When a new entry turns up while all connections are busy, some are moved over.

`Coordinator::reroute` handles failures. Whatever never delivered anything is suspected
first and dropped if there is an alternative. Only if no part of the path can be blamed
does the failure count against the download itself.

- **Mirrors** are used only if there is evidence that they hold the same file: equal size
  and an equal ETag or date, or a known checksum. Size alone is not accepted. They never
  see cookies, tokens or the referring page.
- **Servers.** All addresses of a host are used. Each response is checked like any other,
  so a server with an outdated copy is dropped without harm. Bad ones are avoided for 10
  minutes.
- **Interfaces** beyond the preferred one are used only if the user turns that on, and VPN
  and direct connections are not combined unless that is allowed separately. Connections
  through the preferred interface are not bound to it, so the system's routes still apply.
  The others use `IP_UNICAST_IF` as well as binding the source address, because Windows may
  otherwise still choose the route with the lowest metric.
- **Interfaces a server refuses.** If a server answers 401, 403, 404 or 410 only over an
  extra interface, that interface is dropped for the download. If the download then
  succeeds, the host is remembered for 30 days.

Behind a proxy only one interface is used, and servers are not chosen, because the proxy
does that.

`Source` is also the extension point for other protocols: workers only ask it for a range
of the file and do not know about HTTP requests.

### Data caps

Bytes are counted at the TCP level, in both directions, for the interface that owns the
connection's local address. That includes headers and encryption, but not packet headers or
retransmissions, so a provider counts a few percent more. DNS lookups by the system and
other programs are not counted.

When a cap is used up, the interface is taken out within a tenth of a second. What is on
its way by then still arrives, so a cap can be exceeded slightly. If no interface is left,
the download pauses with a reason. It does not continue by itself yet; that belongs to the
queue in M4. Traffic through a proxy on this computer cannot be assigned to an adapter and
is not capped.

### Encrypted DNS

`dns.rs` speaks RFC 8484 itself. If the service fails, downloads fail too; falling back to
the system's DNS would silently undo what the user asked for. Built-in providers are
addressed by IP. A custom service with a name is looked up through the system once.

### Files in remote archives

A file inside a ZIP archive is an ordinary download with an offset, so it gets several
connections, resuming and mirrors for free. After the last byte it is unpacked, checked
against its CRC and size, and only then renamed. The archive's ETag or date is stored when
the file is added. If the archive changes afterwards, the stored offset would point at
something else, so the download fails with `RemoteChanged`.

## Failures

`retry::reaction` sorts errors into four groups:

| Group | Examples | Effect |
|-------|----------|--------|
| Retry | Lost connection, timeout, 500 | Exponential backoff with jitter; gives up after 10 failures without progress |
| Back off | 429, 503 | Drop this connection while others work; `Retry-After` is respected up to 10 minutes |
| Refused | 403, 404, 410 | Others finish their work first; then fail. After earlier success, 401, 403 and 410 become `LinkExpired` |
| Stop | Disk full, bad certificate, changed file | Stop at once, keep progress |

Failures while Windows reports no internet do not count. The download waits and tries
again every 3 seconds. "Local network only" also counts as offline here, because virtual
adapters (WSL, Hyper-V) keep reporting a local network after the real one is gone.

## The desktop app

`app/src-tauri` is a thin layer over the engine; `app/src` is the interface.

```
engine events --> hub (every 100 ms) --> one "update" event --> store --> views
                   |
                   +--> tray text, taskbar progress, notifications
views --> api.ts --> commands.rs --> Backend --> engine
```

- **`hub`** collects the engine's events and sends at most ten updates per second, however many
  downloads run. It also keeps what the interface cannot ask for later: ten minutes of speeds
  and the last 200 log entries of each download, in memory only. It sleeps while nothing is
  being downloaded. If it ever misses events, it tells the page to load everything again.
- **`store.svelte.ts`** holds the state of the page. The fast-changing numbers of a row are
  separate from the rest, so progress redraws one row and does not filter or sort the list.
- **The list** draws only the visible rows. With 5,000 entries, scrolling took at most 10.5 ms
  per frame and a search 12 ms on the development machine.
- **Texts** are in `app/locales`, used by both Rust and the page, see [Languages](#languages).

### What the page may do

The page is treated as untrusted. It has only the commands listed for its window in
`app/src-tauri/capabilities`; the small window for adding links gets fewer than the main one.
None of them takes a file path to open: files and folders are opened by the ID of a download.
The clipboard is read in Rust, and only a web address is passed on. A strict content security
policy allows no remote content.

### Windows are destroyed, not hidden

WebView2 needs far more memory than the rest of the program. Closing the main window removes
it completely, and the tray brings up a new one in about a second. The page therefore has no
state worth keeping: it asks for a snapshot when it starts.

### Snap layouts with a custom title bar

Windows 11 offers its layouts only over a window that answers `HTMAXBUTTON`, and WebView2 does
not. `native::MaximizeButton` is an invisible window above the page's maximize button that
does. It reports hovering and pressing to the page, which draws the button. Windows creates
such a window only for programs whose manifest names Windows 10, hence `app.manifest`.

### Colours and glass

`lib/theme.ts` takes hue and strength from the colour that the user chose; `app.css` fixes the
lightness of every role, in OKLCH. So any colour works with both themes and texts stay readable;
a test checks the contrast (4.5 : 1) for all presets and for extreme colours.

The background of the window is one of three:

- **Solid**: the page paints everything. The fallback for Windows 10, for people who turned off
  transparency effects, and for contrast themes.
- **Mica** ("Soft"): title bar and sidebar are transparent and show a little of the wallpaper.
- **Glass**: acrylic. The whole page is partly transparent and shows the windows behind, blurred.
  Windows makes it grey when the window is not in front; `native::keep_glass` answers
  `WM_NCACTIVATE` so that it stays. The clearest setting keeps 45 percent of the window's own
  colour, because texts must stay readable in front of a white page as well. The test for this
  uses colours measured on photographs of the screen.

A window with a backdrop must have no surface of its own (`no_redirection_bitmap`): otherwise that
surface is white and hides it.

### Languages

There are ten, in `app/locales`, for the page and for Rust (tray, notifications). The extension has
its own few texts in `extension/static/_locales`. Tests check that every language has all keys and
the same placeholders; a missing text is also a type error. Plurals follow `Intl.PluralRules`, so a
language can have more forms than English, such as `list.count.few` in Russian. Numbers, dates and
percentages come from `Intl` as well.

To add a language:

1. Translate `app/locales/en.json` and `extension/static/_locales/en/messages.json`.
2. Add a line to `app/src/lib/languages.ts`, to `languages!` in `app/src-tauri/src/text.rs`, and to
   `extension/src/languages.ts`.
3. If its script is missing in Segoe UI, add a font in `app.css`.

### Starting with Windows

`autostart.rs` sets the usual value in the registry (`CurrentVersion\Run`). That is the only place
where it is kept, because the task manager can change it as well. The introduction offers it and
not the installer, as the spec has it: every update runs the installer again, which would then have
to remember the answer.

### Updates

`update.rs` uses the updater of Tauri. The address and the public key become part of the
configuration only when `scripts/release.ps1` builds a release with them. Without them, and
in copies that were not installed, the settings say that there are no updates.

- The installer has to be signed with our key, and the signature contains the version
  (`requireSignedVersion`). So whoever controls the server can neither make up an update nor offer
  an old version with known gaps as a new one.
- Nothing is installed without a click. The engine saves and ends before the installer starts.
- A browser keeps the native host running, so `installer.nsh` moves the old one away instead of
  replacing it. The browser goes on with it until it connects again.

The updater brings a second HTTP client (`reqwest`) and a second TLS provider. It follows the proxy
setting, but not encrypted DNS or the choice of networks.

### Right-to-left

All spacing uses logical properties, so Persian and Arabic mirror the layout without extra rules. These
stay as they are in every language: the window buttons, which Windows also keeps on the right;
the time axis of the speed graph; addresses and paths. File names read in their own direction
but line up with the text around them. Keyboard shortcuts use the position of a key, because
with a Persian layout Ctrl+K is not the letter K.

### Settings and notifications

Settings are one JSON value in the engine's database. The proxy address can contain a password,
so it is encrypted with DPAPI for the current user. Notifications need an ID registered under
`HKCU\Software\Classes\AppUserModelId`; the program does this at start. They appear only while
the window is not in front.

### After a download

`after.rs` does what the user wants with a complete file, in this order: scan, unpack, delete
the archive, open. What is still to do is saved with the download, so it continues after a
restart. A problem here does not make the download fail; it is shown next to it.

- **Scanning** runs `MpCmdRun.exe`. Its exit codes mean different things at different times, so
  it also counts as a threat if the file is gone afterwards. Nothing else happens to that file.
- **Unpacking** uses `archiveint.dll`, the copy of libarchive that Windows uses itself. It is
  written in C and reads files from strangers, so it runs in a process of its own: our program
  with another argument. It works in a temporary folder that gets its name at the end. Links in
  archives are skipped, names are cleaned like those of downloads, the mark of the web is copied
  to each file, and it stops before the disk is full.
- **Opening a file** can only be chosen for a single download, never for all of them.

### Links from elsewhere

`links.rs` finds addresses in text; the page has no parser of its own, so its preview shows
what will be downloaded. A text or pattern can stand for 10,000 links at most.

Watching the clipboard is off at first. When on, the program compares a counter of Windows
twice per second, and reads the clipboard only after a change. It offers a link only if it is
the whole text and ends like a file of one of the categories. The small window then appears
without taking the keyboard from the program in front. It asks the server for the name and size.

### Downloads from browsers

```
extension --> nexload-native-host.exe --> named pipe --> browser.rs --> small window --> engine
       native messaging          one per user    handoff.rs
```

- **Messages** are defined in `crates/ipc` and mirrored in `extension/src/messages.ts`. Each
  carries a version. Both ends of the pipe check every message, and the host also checks who
  started it. The pipe is open only to the same user, and the host makes sure that the same
  user is at the other end before it sends any cookies.
- **The host** holds no state. It passes messages on, and starts the program if it has to. The
  extension opens a connection for each conversation and closes it again, so nothing of ours
  runs in between.
- **Who decides.** The rules are settings of the program. The extension remembers the last ones
  to judge whether the program is worth starting, and asks for fresh ones before it takes a file.
- **The browser gives up a download only when we have it.** Some links work once, and some
  servers trust only the browser. So the program first asks the server for the file with the
  browser's cookies. The browser holds its own download for that long, at most ten seconds, and
  simply goes on if we cannot get the file, if nobody answers, or if anything else goes wrong.
- **Which address.** A link often leads to a temporary address. What the user clicked is tried
  first, since it will usually still work tomorrow, then the address that the browser ended up
  with. An answer counts only if it has the size that the browser saw, or is at least not a web
  page in place of a file.
- **What the page knows.** Cookies stay in Rust (`handoff.rs`). The small window gets a number,
  an address, a name and a size, and answers with the number.
- **Cookies** come from the request that became the download, as `webRequest` shows it: that
  includes cookies of private windows and logins by HTTP. If a link was chosen from a menu there
  was no such request, so the extension asks for the cookies of that address in that tab's store.
  Forms and `blob:` addresses cannot be repeated and stay in the browser.
- **New links for old downloads.** If a download stopped because its link expired, the next
  download from the browser with the same name and size continues it, without a question. After
  *Refresh link*, one of the two is enough, for half an hour.
- **Which browser it is** matters only for the list in the settings. Brave and others pretend to be
  Chrome, so the native host looks at the program that has started it (`parent.rs`).
- **Three editions.** The one that comes with the program has a `key`, which fixes its ID. Stores
  refuse that and assign IDs, so `CHROMIUM_EXTENSIONS` lists several. The edition for the stores of
  Chrome and Edge also offers no videos on YouTube, because of Google's rules. Firefox's needs
  version 140, the first that asks users about data that leaves the browser; native messaging counts.

The browsers differ in one place. Chrome and Edge ask extensions for a file name and wait for the
answer (`onDeterminingFilename`), so the user sees nothing until we have decided. Firefox only
reports that a download began. A very small file is complete before we have answered, and then
stays there.

### Videos

```
button on a video --> extension --> native host --> media.rs --> window with qualities
                                                       |                  |
                          yt-dlp, or playlists <-- nexload_media::inspect    | the user picks one
                                                                          v
                     ffmpeg <-- nexload_media::MediaRunner <-- engine <-- a download with a plan
```

- **Plans.** A video is often hundreds of pieces, or picture and sound apart. Such a download has
  a *plan*: text that the engine saves but does not understand. `EngineConfig::runner` carries it
  out with a `Task`, which fetches pieces in parallel and reports progress. Everything else is
  as usual: queues, speed limits, interfaces, retries, pausing. Pieces are in a hidden folder
  `.nexload-<id>` next to the file, until they have become one file.
- **Plans are recipes, not lists.** They name a playlist and a quality, not the pieces. Addresses
  of pieces expire, so the playlist is read again after a pause. Complete pieces are kept.
- **Who is asked first.** For sites that yt-dlp knows, yt-dlp. For all others, the playlists and
  files that the browser has loaded, and yt-dlp after that. Advertisements have playlists too,
  so the one that is as long as the video in the page is preferred.
- **yt-dlp** gets our Deno, ffmpeg, proxy and speed limit by arguments and ignores its own
  configuration files. Its output is read tolerantly: unknown fields are ignored and missing
  ones have a default. It downloads by itself, since many sites need its tricks for that too.
- **Cookies** go to yt-dlp only if the site does not work without them, and only those of the
  page's address. They are in a temporary file while yt-dlp runs. The window that shows the
  qualities never sees them, and they are forgotten when it closes.
- **Child processes** belong to a job object that ends with our program, so none is left behind.
- **Copy protection** (DRM) is recognised and refused with a message. Playlists encrypted with
  plain AES-128, whose key any player gets, are not DRM and work.

**Components.** The programs are not in the installer. When the user agrees, `components.rs`
downloads them with our own engine from the releases of their projects on GitHub (for ffmpeg, the
builds that ffmpeg.org links to), compares the SHA-256 with the one that GitHub states, unpacks
them in our separate process and runs each once. Only then does it replace the old version. New
versions are looked for once a day, and after a failure that an update may cure.

**In the browser.** `media.ts` watches answers for playlists by type and name, and for files that
a player has asked for. Single pieces are ignored. The list is per tab, in `storage.session`, and
starts anew with each page. The button (`video.ts`) is one element in a closed shadow tree. It is
in the top layer, so that it also appears over a full-screen player. It avoids corners where the
player has buttons of its own, ignores clicks made by scripts, and styles itself without style
sheets, which many pages forbid.

### Playing an unfinished file

An unfinished file has an ending that no player knows. *Play* gives it a second name in a hidden
folder next to it: a hard link, which needs no space. Windows lets us rename the file at the end
even while a player has it open. Second names are deleted when the download ends, or at the next
start if a player still had the file.

### Categories

Categories are settings, not a table: a name, file types and a folder. The page uses them to
sort the list, and the engine gets them as plain rules from type to folder, applied once the
final name is known. A category that the user picked is kept with the download.

## Decisions

### Sparse files instead of plain preallocation

The spec asks for the file to be preallocated. On NTFS, the first write near the end of a
file that was merely extended makes Windows zero-fill everything before it. With segments,
that happens immediately. `WindowsPlatform::allocate` sets the sparse flag first.

Measured with `cargo run --release -p nexload-engine --example allocation -- <folder> 4`:
4 GB, 8 segments written in turns, drive D: of the development machine, 2 rounds.

| | First write to the last segment | Whole file |
|---|---|---|
| Extended only | 26.2 s, 22.2 s | 57.4 s, 51.9 s |
| Sparse | 0.28 ms, 0.29 ms | 30.5 s, 30.2 s |

The cost: free space is checked at the start but not reserved, so a disk can still fill up
during a download. That case keeps all progress and is tested. Effects on fragmentation
were not measured. FAT and exFAT have no sparse files and show the slow behaviour.

### `hyper` connections instead of a pooling client

One `Connection` is one TCP connection, so "8 connections" is literally true and HTTP/2
cannot merge them. It also gives the control that M2 needs over source and server
addresses. Redirects and proxies are implemented in `http.rs` as a consequence.

### Credentials

- `Cookie` and `Authorization` headers are stored encrypted with DPAPI for the current user,
  because a download may need them after a restart. They are deleted as soon as the download is
  complete, or with it.
- They are sent only to the host they were given for, also after redirects, and never
  from HTTPS back to HTTP.
- Logged URLs have no query and no login, since both often hold secrets. The database does
  store the full URL.

### One engine per database

SQLite runs in exclusive locking mode. A second process that opens the same database gets a
clear error instead of overwriting progress.

### Checkpoint interval

Progress is saved every 2 seconds. If flushing is slow, the pause grows to ten times the
duration of the last flush, up to 30 seconds, so that slow disks are not kept busy.

## Windows version

`GetNetworkConnectivityHint` needs Windows 10 version 2004 (build 19041) or later. On older
versions the program does not start.

## Known gaps

- `Set-Cookie` in redirects is ignored. Downloads from a browser then use the address after the
  redirects, whose cookies the browser has.
- The browser extension is loaded by hand until it is in the stores, see `store/README.md`.
- Brave, Opera and Vivaldi have not been tried. They are said to find native hosts where Chrome does.
- A download manager that filters network traffic, such as IDM, takes files before the browser
  and its extensions see them.
- Proxy scripts (PAC) are used when their address is set in Windows. Automatic discovery
  (WPAD) is not, because it can delay the first download by seconds. Only the first proxy
  a script names is tried.
- "Playable" is an estimate: 2 percent of the file, plus the last 1 percent for MP4. An MP4
  index larger than that is not noticed.
- Archives in several volumes are not unpacked.
- A video cannot get a new link when its address expires. Its page has to be opened and the
  download started again.
- Videos made of pieces, and those that yt-dlp downloads, cannot be played before they are
  complete.
- From playlists we take only the default language of the sound, and DASH with several periods
  only works where yt-dlp supports it.
- Players that log in with a header of their own (`Authorization`) are not supported, and cookies
  are sent only to the server of the playlist.
- YouTube sometimes asks a network to prove that it is not a robot. We do not work around this.
  Being signed in, in the browser, usually helps.
- A schedule needs the running program; it does not wake the computer.
- The eight languages added last were translated by a machine and not yet read by native speakers.
- Binding to a second real adapter was not verified on hardware, see
  [`TESTING.md`](TESTING.md).
