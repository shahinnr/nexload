// Collects what the program needs to download a link as the browser would.

import { api, isFirefox } from './browser'
import type { Address, Link } from './messages'
import { referrerFor } from './rules'

/** Where the cookies of a tab are: private windows and containers have their own. */
export async function cookieStore(tab: chrome.tabs.Tab | null): Promise<string | undefined> {
  if (tab?.id === undefined) return undefined
  if (isFirefox) return (tab as { cookieStoreId?: string }).cookieStoreId
  const stores = await api.cookies.getAllCookieStores()
  return stores.find((store) => store.tabIds.includes(tab.id!))?.id
}

export async function cookiesFor(url: string, storeId?: string): Promise<string | null> {
  const details: chrome.cookies.GetAllDetails = { url }
  if (storeId) details.storeId = storeId
  // Otherwise Firefox refuses to answer if the user separates sites strictly.
  if (isFirefox) Object.assign(details, { firstPartyDomain: null })
  const cookies = await api.cookies.getAll(details)
  return cookies.map(({ name, value }) => (name ? `${name}=${value}` : value)).join('; ') || null
}

/** A link that the user has chosen, but the browser has not asked for. */
export async function linkFrom(url: string, page: string | null, store?: string): Promise<Link> {
  const address: Address = {
    url,
    cookies: await cookiesFor(url, store),
    authorization: null,
  }
  return {
    addresses: [address],
    page,
    referrer: referrerFor(page, url),
    userAgent: navigator.userAgent,
    name: null,
    size: null,
  }
}
