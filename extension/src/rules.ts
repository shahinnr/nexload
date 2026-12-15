// Decides which downloads to take from the browser.

import type { Rules } from './messages'

export interface Candidate {
  name: string | null
  size: number | null
  /** The site with the link, and those that the file comes from. */
  hosts: string[]
}

export function wants(rules: Rules, file: Candidate): boolean {
  if (!rules.enabled) return false
  if (file.hosts.some((host) => isExcluded(rules, host))) return false
  if (file.size !== null && file.size < rules.minSize) return false
  return rules.types === null || rules.types.includes(extension(file.name ?? ''))
}

export function isExcluded(rules: Rules, host: string): boolean {
  return rules.excluded.some((site) => belongsTo(host, site.toLowerCase()))
}

/** Google forbids extensions in its store to help with downloads from here. The program itself
 *  still takes such addresses. */
const forbiddenInStore = ['youtube.com', 'youtube-nocookie.com', 'youtu.be']

export function mayOfferVideos(host: string, fromStore: boolean): boolean {
  return !fromStore || !forbiddenInStore.some((site) => belongsTo(host, site))
}

const belongsTo = (host: string, site: string) => host === site || host.endsWith(`.${site}`)

/** In lower case and without the dot. */
export function extension(name: string): string {
  const dot = name.lastIndexOf('.')
  return dot < 0 ? '' : name.slice(dot + 1).toLowerCase()
}

export function isWebAddress(url: string | undefined | null): url is string {
  return /^https?:\/\//i.test(url ?? '')
}

export function hostOf(url: string | undefined | null): string | null {
  return isWebAddress(url) && URL.canParse(url) ? new URL(url).hostname : null
}

/** The name that an address suggests. */
export function nameOf(url: string): string {
  const last = new URL(url).pathname.split('/').pop() ?? ''
  try {
    return decodeURIComponent(last)
  } catch {
    return last
  }
}

/** What browsers tell a server about the page with the link, unless the page says more. */
export function referrerFor(page: string | null, url: string): string | null {
  if (!isWebAddress(page) || !URL.canParse(page)) return null
  const [from, to] = [new URL(page), new URL(url)]
  if (from.protocol === 'https:' && to.protocol !== 'https:') return null
  if (from.origin !== to.origin) return `${from.origin}/`
  return from.origin + from.pathname + from.search
}
