// Takes downloads from the browser and gives them to the program.

import { withApp } from './app'
import { api, isFirefox } from './browser'
import { takeBypass } from './bypass'
import { flash } from './icon'
import { cookiesFor, cookieStore } from './links'
import type { Address, Link } from './messages'
import { requests, settled } from './requests'
import { hostOf, isWebAddress, wants } from './rules'
import { state } from './state'

type Item = chrome.downloads.DownloadItem

/** Must be called while the background script starts, so that events can wake it. */
export function watchDownloads(): void {
  if (isFirefox) {
    api.downloads.onCreated.addListener((item) => void take(item))
    return
  }
  // Until we say something, Chrome neither asks for a place nor shows the download.
  api.downloads.onDeterminingFilename.addListener((item, suggest) => {
    void take(item).finally(() => {
      try {
        suggest()
      } catch {
        // We have cancelled it.
      }
    })
    return true
  })
}

/** Whether the download is of a kind that another program could repeat. */
export function canBeRepeated(item: Item): boolean {
  const last = item.finalUrl || item.url
  return (
    item.state === 'in_progress' &&
    !item.byExtensionId &&
    isWebAddress(last) &&
    // The answer to a form would be something else without the form.
    (requests.get(last)?.method ?? 'GET') === 'GET'
  )
}

async function take(item: Item): Promise<void> {
  try {
    if (!canBeRepeated(item) || (await takeBypass())) return
    if (await offer(item)) {
      await giveUp(item.id)
      await flash()
    }
  } catch (error) {
    // The browser then simply goes on.
    console.warn('The download stays in the browser.', error)
  }
}

async function offer(item: Item): Promise<boolean> {
  const last = item.finalUrl || item.url
  const seen = requests.get(last)
  if (seen && !(item.totalBytes > 0)) await settled(seen)
  const tab = await tabOf(seen?.tab)
  const page = tab?.url || item.referrer || null
  const size = [item.totalBytes, item.fileSize, seen?.size].find((n) => n && n > 0) ?? null
  const name = item.filename.split(/[\\/]/).pop() || null
  const urls = [page, item.url, last]
  const file = { name, size, hosts: urls.map(hostOf).filter((host) => host !== null) }

  const { status, paused } = await state()
  return withApp(async (app) => {
    // Our rules may be old. But if they clearly say no, the program need not be started.
    const wake = !paused && (!status || wants(status.rules, file))
    const reply = await app.ask({ ask: 'expecting', file: { name, size } }, wake)
    // It may be the new link that the user fetches for a download that has stopped.
    const expected = reply.answer === 'expected' && reply.expected
    const rules = reply.status?.rules
    if (!expected && (paused || !rules || !wants(rules, file))) return false

    const link = await describe(item, page, tab)
    // Small files may be complete by now.
    const [now] = await api.downloads.search({ id: item.id })
    if (now?.state !== 'in_progress') return false
    const { answer } = await app.ask({ ask: 'takeOver', link: { ...link, name, size } }, true)
    return answer === 'done'
  })
}

/** Removes the download from the browser. The program has it now. */
async function giveUp(id: number): Promise<void> {
  await api.downloads.cancel(id)
  const [now] = await api.downloads.search({ id })
  // Firefox does not wait for us, so a small file may have arrived in the meantime.
  if (now?.state === 'complete') await api.downloads.removeFile(id)
  await api.downloads.erase({ id })
}

/** The tab that asked for the file, or the one with the link if it opened a new tab. */
async function tabOf(id: number | undefined): Promise<chrome.tabs.Tab | null> {
  if (id === undefined || id < 0) return null
  try {
    const tab = await api.tabs.get(id)
    if (isWebAddress(tab.url) || tab.openerTabId === undefined) return tab
    return await api.tabs.get(tab.openerTabId)
  } catch {
    // It is closed already, as tabs that were opened for a download are.
    return null
  }
}

async function describe(
  item: Item,
  page: string | null,
  tab: chrome.tabs.Tab | null,
): Promise<Link> {
  const store = await cookieStore(tab)
  const address = async (url: string): Promise<Address> => {
    const seen = requests.get(url)
    return {
      url,
      cookies: seen ? seen.cookies : await cookiesFor(url, store),
      authorization: seen?.authorization ?? null,
    }
  }
  const last = item.finalUrl || item.url
  const addresses = [await address(last)]
  const first = requests.get(item.url)?.method ?? 'GET'
  if (item.url !== last && isWebAddress(item.url) && first === 'GET') {
    addresses.unshift(await address(item.url))
  }
  return {
    addresses,
    page: isWebAddress(page) ? page : null,
    referrer: requests.get(last)?.referrer || item.referrer || null,
    userAgent: navigator.userAgent,
    name: null,
    size: null,
  }
}
