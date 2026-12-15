# Bringing the extension into the stores

| Store | For | Account |
| --- | --- | --- |
| [Chrome Web Store](https://chrome.google.com/webstore/devconsole) | Chrome, Brave, Opera, Vivaldi, and Edge too | once 5 USD, only from [these countries](https://developer.chrome.com/docs/webstore/register#supported-countries) |
| [Microsoft Edge Add-ons](https://partner.microsoft.com/dashboard/microsoftedge) | Edge | free, with a personal Microsoft account |
| [Firefox Add-ons](https://addons.mozilla.org/developers/) | Firefox | free |

## Before the first time

1. Find a place for the website, with an address that starts with `https://`. The stores ask for a
   privacy policy, and their testers need the program.
2. Enter that address and a public e-mail address for questions into
   [`extension/package.json`](../extension/package.json), as `homepage` and `bugs.email`.

## Each time

1. In Chrome's and Edge's stores, create the item with the package and save it as a draft. This
   shows its ID. Only the first time: add the ID to `CHROMIUM_EXTENSIONS` in
   [`crates/ipc/src/lib.rs`](../crates/ipc/src/lib.rs). Without it, the program refuses the
   extension from the store, and the testers will reject it. Firefox's ID is fixed already.
2. Build:

   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\release.ps1
   powershell -ExecutionPolicy Bypass -File scripts\store.ps1
   ```

3. Put all of `target\store\site` on the website. If copies of the program update themselves, see
   the README for what else belongs there.
4. Fill in the forms with the texts below and the pictures from `target\store\images`, and submit.
5. When a page is public, enter its ID as `CHROME_STORE`, `EDGE_STORE` or `FIREFOX_STORE` in
   [`register.rs`](../app/src-tauri/src/register.rs) and release the program again. From then on,
   *Connect* opens that page in the browser. Firefox's ID here is the name in the page's address.

A new version of the extension needs a higher `version` in `extension/package.json`.

## Packages

| File | Where |
| --- | --- |
| `nexload-chrome-edge-*.zip` | Chrome and Edge |
| `nexload-firefox-*.zip` | Firefox |
| `nexload-firefox-source-*.zip` | Firefox, where it asks for the source code |

The package for Chrome and Edge offers no videos on YouTube. Google's rules forbid help with
downloading what one has no right to, and extensions for YouTube are the usual victims. The program
still takes such addresses when they are pasted. This choice is `mayOfferVideos` in
`extension/src/rules.ts`.

## Texts

Category: *Tools* (Chrome), *Productivity* (Edge), *Download Management* (Firefox). Name and short
description come from the package, in ten languages.

### Description, English

> Nexload passes downloads from your browser to the Nexload download manager for Windows, which
> fetches them over several connections and goes on where it stopped after a break.
>
> This extension needs the free program Nexload on your computer. You get it from the website that
> is linked on this page.
>
> • Click a download as usual. A small window asks where the file goes.
> • Choose among all links of a page, by type or with a search.
> • Download videos and sound that a page offers, in the quality you want.
> • Turn it off for one site or everywhere. Hold Alt while you click to leave a file to the browser.
> • Ten languages.
>
> Nothing is sent to us. The extension talks only to the program on your own computer. Please
> download only what you are allowed to.

### Description, Persian

> Nexload دانلودهای مرورگر را به مدیریت دانلود Nexload برای ویندوز می‌دهد. برنامه فایل را با چند اتصال
> می‌گیرد و بعد از قطع شدن از همان‌جا ادامه می‌دهد.
>
> این افزونه به برنامهٔ رایگان Nexload روی رایانهٔ شما نیاز دارد. آن را از سایتی که در همین صفحه پیوند شده بگیرید.
>
> • مثل همیشه روی دانلود بزنید. یک پنجرهٔ کوچک می‌پرسد فایل کجا برود.
> • از میان همهٔ لینک‌های یک صفحه، بر اساس نوع یا با جستجو انتخاب کنید.
> • ویدیو و صدایی را که صفحه ارائه می‌کند با کیفیت دلخواه بگیرید.
> • برای یک سایت یا کلاً خاموشش کنید. با نگه داشتن Alt هنگام کلیک، فایل در مرورگر می‌ماند.
> • ده زبان.
>
> چیزی برای ما فرستاده نمی‌شود. افزونه فقط با برنامهٔ روی رایانهٔ خودتان حرف می‌زند. لطفاً فقط چیزی را دانلود
> کنید که اجازه‌اش را دارید.

### Privacy (Chrome and Edge)

**Single purpose:** Passing downloads that the user starts in the browser to the Nexload download
manager on the same computer.

| Permission | Why |
| --- | --- |
| `contextMenus` | Adds "Download with Nexload" to links, and "Download all links" to pages. |
| `cookies` | Many servers give a file only to a browser that is logged in. For a link that the user chooses from the menu, the extension reads the cookies of that address and passes them to the program for this download. |
| `downloads` | Notices a download that the browser begins, and cancels it after the program has taken it over. |
| `nativeMessaging` | Talks to the program Nexload on the same computer. Without it the extension has no function. |
| `scripting` | Reads the links of the current page when the user asks to choose among them, and starts the content script in tabs that are already open at installation. |
| `storage` | Remembers the settings from the program and whether the user has turned the extension off. |
| `webRequest` | Only observes. It gives the headers that the server of a download expects, and shows which media files a page has loaded, so that the user can choose one. |
| Host permissions | Files may come from any site, and the user may start a download on any page. |

**Remote code:** No.

**Data usage:** tick *Authentication information* (cookies for the file), *Web history* (address of
the page with the link) and *Website content* (links and media addresses). All of it goes only to
the program on the same computer. The three statements below it are true: nothing is sold, used for
other purposes, or used for credit decisions.

**Privacy policy:** `<homepage>/privacy.html`

### Notes for testers

> The extension works with the Windows program Nexload, which is free. Please install it from
> <homepage> and start it once; no account is needed. Then click any link to a ZIP file of 1 MB or
> more: a small window of Nexload opens and asks where to save it. Without the program, the button
> in the toolbar says that Nexload was not found.
>
> The extension exchanges data only with that program, through native messaging
> (app.nexload.host).

For Firefox add: *The package is made by esbuild without minifying. The source code package has a
README.md with the two commands that build it.*

## Pictures

`images` has four pictures of 1280 × 800 in English and Persian, a tile of 440 × 280 for Chrome, and
the logo in 300 × 300 for Edge.
