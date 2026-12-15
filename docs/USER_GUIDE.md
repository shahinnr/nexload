# User guide

- [Install](#install)
- [Download something](#download-something)
- [Connect your browser](#connect-your-browser)
- [Videos](#videos)
- [Queues and schedules](#queues-and-schedules)
- [Faster, or out of the way](#faster-or-out-of-the-way)
- [Make it yours](#make-it-yours)
- [Keyboard](#keyboard)
- [When something goes wrong](#when-something-goes-wrong)
- [Your data](#your-data)

## Install

Nexload runs on Windows 10 (version 2004) or later, 64-bit. There are two versions:

- **Installer** (`Nexload_…_x64-setup.exe`). Needs no administrator. Can update itself.
- **Portable** (`Nexload_…_x64-portable.zip`). Unpack it and start `nexload.exe`. Everything stays in
  the folder `data` next to the program. To update it, replace all other files.

**"Windows protected your PC".** Windows shows this for programs without a paid certificate.
If you got the file from the place you trust, choose *More info*, then *Run anyway*.

At the first start, Nexload asks for a language and look, a folder for downloads, and your
browser. You can skip this; all of it is in the settings too.

Closing the window leaves Nexload running next to the clock, so that downloads go on. To end it,
right-click the icon there.

## Download something

- Press Ctrl+V in Nexload, or drop a link onto the window.
- In any program, copy a link and press Ctrl+Shift+D.
- *Add several links* takes any text with links in it, text files, and patterns such as
  `https://example.com/photo[001-100].jpg`.

Nexload puts files into a folder for their type. You can pause at any time, close the program or
lose the connection: the download continues where it was. Double-click a download for details,
such as the connections, the speed and the log.

If a download is a ZIP file, you can take single files out of it without downloading the rest.

## Connect your browser

1. In *Settings*, *Browser*, choose *Connect* next to your browser and follow the steps.
2. Click a download in the browser as usual. Nexload asks where to put it.

Hold Alt while clicking to leave one download to the browser. The button in the toolbar of the
browser turns Nexload off, for one site or everywhere. Firefox forgets the extension when it is
closed, until it is available in the store of Firefox.

If you use another download manager, turn off its browser integration. Otherwise it takes the
files first.

## Videos

Move the mouse over a video and click *Download*, or open the button in the toolbar. Choose the
quality, sound only, or subtitles. The first time, Nexload asks to download three free programs that
this needs (about 100 MB).

Copy-protected videos, such as those of most paid services, and live broadcasts cannot be
downloaded. Only download what you are allowed to.

## Queues and schedules

Downloads wait in queues. The pencil next to *Queues* changes them: how many run at once, at
which hours and on which days, and what happens when all are done, such as shutting down the
computer. A queue that has to start by itself needs Nexload to be running; *Start with Windows* in
the settings helps.

## Faster, or out of the way

Nexload finds out by itself how many connections a server likes. In the settings:

- **Speed** sets a limit, and *Smart mode* makes room for other programs.
- **Network** can use several internet connections at once, such as Wi-Fi and a phone, keep a
  cap for data, and avoid metered connections.
- **Connections** sets a fixed number, for servers that need it.

## Make it yours

*Settings*, *Appearance*:

- **Theme**: light, dark, or the same as Windows.
- **Color**: ten colours, or your own with the pipette. *Color the whole window* gives the
  background a little of it.
- **Window background**: *Solid*, *Soft* (a little of your wallpaper) or *Glass*, which shows the
  windows behind. With *Glass* you can choose how transparent it is. *Soft* and *Glass* need
  Windows 11, and are replaced by *Solid* if you have turned off transparency
  effects in Windows.

*Settings*, *General* has the language: English, العربية, Deutsch, Español, فارسی, Français,
हिन्दी, Português (Brasil), Русский, 简体中文.

## Keyboard

| Keys | Action |
|------|--------|
| Ctrl+Shift+D, in any program | Add the link in the clipboard (can be changed) |
| Ctrl+N or Ctrl+V | Add a link |
| Ctrl+K | Find any command or download |
| Ctrl+F | Search |
| Ctrl+A | Select all |
| Ctrl+, | Settings |
| Arrow keys | Move in the list; with Shift, select |
| Space | Pause or resume |
| Enter | Open a finished download, show details of another |
| Delete | Remove |
| Shift+F10 | All actions for a download |

## When something goes wrong

Nexload says what happened and what you can do. *Technical details* below it has the exact error.

| Message | What helps |
|---------|------------|
| The link has expired | Right-click, *Refresh link*, and click the download on its page again. Nothing is lost. |
| The server gives this file only to your browser | Start it in the browser with Nexload turned off. |
| The server refused the download | Many sites need a login. Start the download in the browser, with the extension. |
| The file does not match its checksum | The file or the checksum is wrong. Do not open it; download it again. |
| No video was found | Play the video in the browser first, then use the button of the extension. |
| A site for videos stopped working | *Settings*, *Video*, update yt-dlp. |

For anything else, *Settings*, *Advanced* opens the folder with the logs. They can contain the
addresses of your downloads, so look at them before you send them to somebody.

## Your data

Nexload has no account and collects nothing. It contacts the servers that you download from, and:

- the address for updates, once a day (*Settings*, *Advanced*), if your copy supports updates;
- the pages of yt-dlp, ffmpeg and Deno, if you installed them for videos;
- the DNS service that you chose, if you turned on encrypted DNS.

The list, the settings and the logs are in `%LOCALAPPDATA%\Nexload`, or in `data` next to the portable
version. The uninstaller keeps them unless you tick *Delete the application data*. Your downloads
are never deleted.
