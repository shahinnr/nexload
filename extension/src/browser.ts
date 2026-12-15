// The differences between browsers.

import type { Browser } from './messages'

/** Firefox calls it `browser`; its `chrome` has no promises everywhere. */
export const api: typeof chrome =
  (globalThis as unknown as { browser?: typeof chrome }).browser ?? chrome

/** Set by the build. */
declare const FIREFOX: boolean
declare const CHROME_STORE: boolean
declare const HOMEPAGE: string
export const isFirefox = FIREFOX
/** Whether this is the edition for the stores of Chrome and Edge. */
export const fromChromeStore = CHROME_STORE
/** Where to get the program. Empty as long as it has no page. */
export const homepage = HOMEPAGE

/** Brave, Opera and Vivaldi count as Chrome here. The native host knows better. */
export const browser: Browser = isFirefox
  ? 'firefox'
  : navigator.userAgent.includes(' Edg/')
    ? 'edge'
    : 'chrome'
