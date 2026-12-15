// Builds the extension for Chromium (Chrome and its relatives) and for Firefox from the same
// code. There are three editions:
//   dist/chromium   comes with the program, for loading it by hand
//   dist/firefox    the same, and also the one for Firefox's store
//   store/chromium  for the stores of Chrome and Edge, see the folder `store` next to `extension`

import { cp, mkdir, rm, writeFile } from 'node:fs/promises'
import { readFileSync } from 'node:fs'
import { build } from 'esbuild'

const { version, homepage } = JSON.parse(readFileSync('package.json', 'utf8'))

/** This key gives the extension the same ID on every computer, see `crates/ipc`. Stores have
 *  keys of their own and accept no other. */
const key =
  'MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAjoehC+DIUA1KQciRSFUJgncZW/yconk5iYBl2i6wzCyP' +
  'IfwsdsI9qXoRgxfWKyU/WGU7q56iEXwYU7DX6DeeFOTAkyadbjJOv5tTklup8gUxl5lUvMtE+lYK1D+qhKZ19vAB' +
  'ppkJkfkCvXgfb0ky9rUbKr6upn4yaaKlhj2/eZJGUVbZLdvSX724QB4S4VWB41w1Jl8u228j1D8XwTRazxKuiBIr' +
  'x7lVBJeub9h2AcOucQNyKdKKgY2Ro/NInwi1k422zqRwu64vvAix3Vpq2SIXrad04a15tOMbziRTnm9P79WnkgRV' +
  'ACscQe9qNiBI81N3rB5RHqOg96RlaIFqbQIDAQAB'

const common = {
  manifest_version: 3,
  name: '__MSG_name__',
  description: '__MSG_description__',
  default_locale: 'en',
  version,
  ...(homepage && { homepage_url: homepage }),
  icons: { 16: 'icons/16.png', 32: 'icons/32.png', 48: 'icons/48.png', 128: 'icons/128.png' },
  action: {
    default_popup: 'popup.html',
    default_icon: { 16: 'icons/16.png', 32: 'icons/32.png' },
  },
  permissions: [
    'contextMenus', // "Download with Nexload"
    'cookies', // downloads that need a login
    'downloads', // taking them from the browser
    'nativeMessaging', // talking to the program
    'scripting', // finding the links of a page
    'storage', // the latest settings from the program
    'webRequest', // the headers of a request that becomes a download, and videos in pages
  ],
  host_permissions: ['<all_urls>'],
  content_scripts: [
    {
      matches: ['http://*/*', 'https://*/*'],
      js: ['content.js'],
      all_frames: true,
      match_about_blank: true,
      run_at: 'document_start',
    },
  ],
}

const chromium = {
  ...common,
  minimum_chrome_version: '123',
  background: { service_worker: 'background.js' },
}
const firefox = {
  ...common,
  browser_specific_settings: {
    gecko: {
      id: 'extension@nexload.app',
      // The first version that asks the user about the data below.
      strict_min_version: '140.0',
      // What a download needs goes to the program on the same computer. For Firefox, that
      // counts as leaving the browser.
      data_collection_permissions: {
        required: ['authenticationInfo', 'browsingActivity', 'websiteContent'],
      },
    },
  },
  background: { scripts: ['background.js'] },
}

const editions = [
  { folder: 'dist/chromium', manifest: { ...chromium, key } },
  { folder: 'dist/firefox', manifest: firefox, isFirefox: true },
  { folder: 'store/chromium', manifest: chromium, inChromeStore: true },
]

for (const { folder, manifest, isFirefox = false, inChromeStore = false } of editions) {
  await rm(folder, { recursive: true, force: true })
  await mkdir(folder, { recursive: true })
  await cp('static', folder, { recursive: true })
  await writeFile(`${folder}/manifest.json`, `${JSON.stringify(manifest, null, 2)}\n`)
  await build({
    entryPoints: ['background', 'content', 'popup', 'picker'].map((name) => `src/${name}.ts`),
    outdir: folder,
    bundle: true,
    format: 'iife',
    target: 'es2023',
    define: {
      FIREFOX: String(isFirefox),
      CHROME_STORE: String(inChromeStore),
      HOMEPAGE: JSON.stringify(homepage),
    },
    // Stores want to be able to read it.
    minify: false,
    legalComments: 'none',
  })
  await build({
    entryPoints: ['src/style.css'],
    outdir: folder,
    bundle: true,
    loader: { '.woff2': 'file' },
    assetNames: '[name]',
  })
}
