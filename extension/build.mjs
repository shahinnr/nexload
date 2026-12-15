// Builds the extension for Chromium (Chrome and Edge) and for Firefox from the same code.

import { cp, mkdir, rm, writeFile } from 'node:fs/promises'
import { readFileSync } from 'node:fs'
import { build } from 'esbuild'

const { version } = JSON.parse(readFileSync('package.json', 'utf8'))

/** This key gives the extension the same ID on every computer, see `crates/ipc`. */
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

const targets = {
  chromium: {
    ...common,
    key,
    minimum_chrome_version: '123',
    background: { service_worker: 'background.js' },
  },
  firefox: {
    ...common,
    browser_specific_settings: {
      gecko: { id: 'extension@nexload.app', strict_min_version: '128.0' },
    },
    background: { scripts: ['background.js'] },
  },
}

for (const [target, manifest] of Object.entries(targets)) {
  const folder = `dist/${target}`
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
    define: { FIREFOX: String(target === 'firefox') },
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
