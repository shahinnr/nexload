# Testing by hand

Automatic tests simulate several network interfaces with loopback addresses. That covers
balancing, data caps, refused and vanishing interfaces, but not whether Windows really sends
the traffic through the chosen adapter. This guide does.

## Two internet connections at once

You need two connections with different providers, for example Ethernet or Wi-Fi, and a
phone connected by USB with tethering turned on. **This uses the phone's data plan.**

Turn off any VPN first. While one is active, it is the preferred connection, and Nexload does
not combine it with direct ones.

1. Both connections must be listed, the one that Windows prefers first:

   ```powershell
   .\target\release\nexload-cli.exe interfaces
   ```

   The phone usually shows up as `Ethernet`. Note the numbers under "this month".

2. Open Task Manager, *Performance*, and keep both adapters in view.

3. Download a file of a few hundred megabytes from a server that limits the speed of each
   visitor or is faster than either line:

   ```powershell
   .\target\release\nexload-cli.exe --bond get <URL> -o C:\Downloads
   ```

4. Expected:
   - Task Manager shows traffic on both adapters at the same time.
   - `interfaces` shows that both numbers grew, together by about the size of the file.
   - The download is faster than without `--bond`.

5. Repeat and unplug the phone in the middle. The download must continue on the other
   connection and finish.

If only one adapter carries traffic, look for "dropping a network interface" in the log in
`%LOCALAPPDATA%\Nexload\cli\logs`. Some servers refuse a second address; that is detected and
remembered for 30 days, so try another server.

## Metered connections

Mark a network as metered in the Windows settings (*Network & internet*, then the properties
of the connection). `interfaces` must then show `metered` for it.

## Ctrl+C

Start a download, press Ctrl+C, and continue it with `resume`. It must not start over.

## The desktop app

Automatic tests cover the logic and the interface on top of a made-up backend. These need a
person:

- Hold the mouse over the maximize button on Windows 11. The snap layouts must appear, and
  choosing one must move the window.
- Let a download finish while the window is closed. Both buttons of the notification must work.
- Run it on Windows 10: sidebar and title bar must be a solid colour.
- Move the window between screens with different scaling.
- Use it with a screen reader (Windows+Ctrl+Enter starts Narrator).

## Browsers

The extension was tried in Chrome 158, Edge 159 and Firefox 162 with separate profiles and a
small server: logins, redirects, links that work once or expire, forms, several downloads at
once, excluded sites, pausing, and starting the program. These are left:

- Load the extension as described in the settings, into the browser that you use every day.
- Download a file from a site that needs your login, and one from a cloud drive.
- Open the context menu on a link, an image and the page.
- The same in a private window, after allowing the extension there.
- Choose *Refresh link* for a download, and start it again on the page that opens.
- Update the program while a browser is open. The installer must be able to replace the host.

## Videos

`cargo test` skips the tests that need the real programs, unless `NEXLOAD_TOOLS` names a folder
with `yt-dlp.exe`, `ffmpeg.exe`, `ffprobe.exe` and `deno.exe` somewhere in it:

```powershell
$env:NEXLOAD_TOOLS = "$env:LOCALAPPDATA\Nexload\components"; cargo test -p nexload-media
```

The button was tried in Chrome, Edge and Firefox on pages of our own: players with overlays and
buttons, shadow trees, frames, full screen, strict content security policies and windows that
cover the video. On real sites, only the list of qualities was tried. These are left:

- Download a video from YouTube and from a site that you use, in 1080p with subtitles and as MP3.
- The same for a video that needs your login, with the button of the extension.
- Press *Play* in the details of a large MP4 while it is downloading, and leave the player open
  until the download is complete.
- Look at the button on the sites that you use. It must not cover anything that you need there.

## Release

`scripts/release.ps1`, installing, updating with a running native host, starting again and
uninstalling were tried on Windows 11, and the updater with a key and a server of our own: it
refused a changed file and a wrong version. `axe-core` found nothing in any view, light, dark and
right-to-left. With 5,000 downloads, scrolling kept the full 100 frames per second of the screen,
also on glass. Next to the clock the program used 11 MB (30 MB working set). These are left:

- Install the first release that people get, publish a second one, and update from the first.
- Install on Windows 10 and on a computer that never had WebView2.
- Let native speakers read the translations, above all Arabic, Hindi and Chinese.
- Use the introduction, the settings and the list with Narrator.

## Management

These affect the whole computer, so no test does them:

- In the settings under *Queues*, choose *Shut down*, *Sleep* or *Hibernate* for a queue and
  start a small download in it. A countdown must appear; *Cancel* must stop it. Once, let it
  finish.
- Turn on *Scan with Microsoft Defender* and download the harmless
  [EICAR test file](https://www.eicar.org/download-anti-malware-testfile/). The download must
  show that a threat was found, and must not be unpacked or opened.
- Unpack a ZIP, a 7z and a RAR on Windows 10. What it cannot read must say so.
- Drag a link and several selected links from each browser onto the window.
