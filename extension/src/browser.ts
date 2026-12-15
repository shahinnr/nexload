// The differences between browsers.

import type { Browser } from './messages'

/** Firefox calls it `browser`; its `chrome` has no promises everywhere. */
export const api: typeof chrome =
  (globalThis as unknown as { browser?: typeof chrome }).browser ?? chrome

/** Set by the build. */
declare const FIREFOX: boolean
export const isFirefox = FIREFOX

export const browser: Browser = isFirefox
  ? 'firefox'
  : navigator.userAgent.includes(' Edg/')
    ? 'edge'
    : 'chrome'
