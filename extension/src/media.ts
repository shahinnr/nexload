// Notices the videos and the sound that pages load, so that the user can download them.

import { withApp } from './app'
import { api } from './browser'
import { alarm, flash } from './icon'
import { cookiesFor, cookieStore } from './links'
import type { Address, MediaFile, MediaPage } from './messages'
import { extension, isWebAddress, nameOf, referrerFor } from './rules'

export interface Found {
  url: string
  kind: 'stream' | 'video' | 'audio'
  referrer: string | null
  origin: string | null
  size: number | null
  /** Where in the tab it was. */
  frame: number
  at: number
}

/** What a tab has loaded since it shows its page. */
interface TabMedia {
  /** Without the part after "#". */
  page: string | null
  found: Found[]
}

/** The video that the user means. */
export interface Playing {
  /** `null` if a script feeds the video. */
  url: string | null
  seconds: number | null
  height: number | null
}

const most = 30
/** The program understands no longer ones. */
const longestAddress = 8000
/** Shorter ones are clicks and beeps. */
const smallest = 100_000
/** Pages may load a video just before they change their address to it. */
const justNow = 5000

const streamTypes = /mpegurl|dash\+xml/
const streamNames = ['m3u8', 'mpd']
const videoNames = ['mp4', 'm4v', 'webm', 'mkv', 'mov', 'avi', 'flv', 'ogv', '3gp']
const audioNames = ['mp3', 'm4a', 'aac', 'ogg', 'oga', 'opus', 'flac', 'wav', 'weba']
/** Pieces of something larger, which is on our list itself. */
const piece = /mp2t|iso\.segment/
const pieceNames = ['ts', 'm4s', 'cmfv', 'cmfa']

/** Files count only if a player has asked for them, playlists always. */
export function kindOf(url: string, contentType: string, byPlayer: boolean): Found['kind'] | null {
  const type = contentType.toLowerCase()
  const ending = extension(nameOf(url))
  if (streamTypes.test(type) || streamNames.includes(ending)) return 'stream'
  if (!byPlayer || piece.test(type) || pieceNames.includes(ending)) return null
  if (type.startsWith('video/') || videoNames.includes(ending)) return 'video'
  if (type.startsWith('audio/') || audioNames.includes(ending)) return 'audio'
  return null
}

const withoutFragment = (url: string) => url.split('#', 1)[0]!
const key = (tab: number) => `media${tab}`

export async function mediaOf(tab: number): Promise<TabMedia> {
  const saved = await api.storage.session.get(key(tab))
  return (saved[key(tab)] as TabMedia | undefined) ?? { page: null, found: [] }
}

let last: Promise<unknown> = Promise.resolve()

/** One after the other, so that no change gets lost. */
function change(tab: number, work: (media: TabMedia) => TabMedia | null): void {
  last = last
    .then(async () => {
      const changed = work(await mediaOf(tab))
      if (changed) await api.storage.session.set({ [key(tab)]: changed })
    })
    .catch((error) => console.error('Cannot remember the media of a page.', error))
}

export function withFound({ page, found }: TabMedia, file: Found): TabMedia | null {
  // Players ask again and again, but the first request says when it began.
  if (found.some(({ url }) => url === file.url)) return null
  return { page, found: [...found, file].slice(-most) }
}

export function movedTo({ page, found }: TabMedia, url: string, now: number): TabMedia | null {
  if (page === withoutFragment(url)) return null
  return {
    page: withoutFragment(url),
    // Before the first page there was nothing to forget.
    found: page === null ? found : found.filter(({ at }) => now - at < justNow),
  }
}

type Details = chrome.webRequest.OnResponseStartedDetails & {
  /** Only Firefox knows the whole address of the page. */
  documentUrl?: string
}

function seen(details: Details) {
  const { tabId: tab, url, type } = details
  if (tab < 0) return
  const header = (name: string) =>
    details.responseHeaders?.find((h) => h.name.toLowerCase() === name)?.value ?? ''
  if (type === 'main_frame') {
    // A download leaves the page as it is.
    if (/^\s*attachment/i.test(header('content-disposition'))) return
    change(tab, () => ({ page: withoutFragment(url), found: [] }))
    return
  }
  if (details.method !== 'GET' || (details.statusCode !== 200 && details.statusCode !== 206)) return
  if (url.length > longestAddress) return
  const kind = kindOf(url, header('content-type'), type === 'media')
  if (!kind) return
  const length = header('content-range').split('/')[1] ?? header('content-length')
  const size = kind !== 'stream' && Number(length) > 0 ? Number(length) : null
  if (size !== null && size < smallest) return
  const from = details.documentUrl ?? details.initiator ?? null
  const page = isWebAddress(from) ? new URL(from).origin : null
  const file: Found = {
    url,
    kind,
    size,
    referrer: referrerFor(from, url),
    // Scripts say where they come from when they ask another site, players do not.
    origin: type === 'xmlhttprequest' && page !== new URL(url).origin ? page : null,
    frame: details.frameId,
    at: Date.now(),
  }
  change(tab, (media) => withFound(media, file))
}

/** Must be called while the background script starts, so that events can wake it. */
export function watchMedia(): void {
  api.webRequest.onResponseStarted.addListener(
    seen,
    {
      urls: ['http://*/*', 'https://*/*'],
      types: ['main_frame', 'media', 'xmlhttprequest', 'other'],
    },
    ['responseHeaders'],
  )
  api.tabs.onUpdated.addListener((tab, { url }) => {
    if (url) change(tab, (media) => movedTo(media, url, Date.now()))
  })
  api.tabs.onRemoved.addListener((tab) => {
    last = last.then(() => api.storage.session.remove(key(tab)))
  })
}

/** The most likely ones first: what plays, then what this part of the page has loaded, and
 *  playlists before files. The first playlist usually lists all qualities. */
export function sorted(found: Found[], frame: number, playing: string | null): Found[] {
  const rank = (file: Found) =>
    (file.url === playing ? 0 : 4) + (file.frame === frame ? 0 : 2) + (file.kind === 'stream' ? 0 : 1)
  return found.toSorted((a, b) => rank(a) - rank(b) || a.at - b.at)
}

function acceptedLanguages(): string {
  const quality = (i: number) => (i ? `;q=${Math.max(1, 10 - i) / 10}` : '')
  return navigator.languages.map((language, i) => language + quality(i)).join(',')
}

interface Wish {
  tab: chrome.tabs.Tab
  /** `null` if the user has chosen one of the files. */
  page: string | null
  found: Found[]
  playing?: Playing
}

/** Opens the window in the program that asks for the quality. */
async function offer({ tab, page, found, playing }: Wish): Promise<void> {
  const store = await cookieStore(tab)
  const address = async (url: string): Promise<Address> => ({
    url,
    cookies: await cookiesFor(url, store),
    authorization: null,
  })
  const file = async ({ url, referrer, origin }: Found): Promise<MediaFile> => ({
    ...(await address(url)),
    referrer,
    origin,
    height: url === playing?.url ? playing.height : null,
  })
  const media: MediaPage = {
    page: page === null ? null : await address(page),
    title: clean(tab.title),
    userAgent: navigator.userAgent,
    languages: acceptedLanguages() || null,
    seconds: playing?.seconds ?? null,
    found: await Promise.all(found.map(file)),
  }
  await withApp((app) => app.ask({ ask: 'media', media }, true))
}

/** The program takes no line breaks, and no more than 1000 bytes. */
export function clean(title: string | undefined): string | null {
  const text = (title ?? '').replace(/\p{Cc}+/gu, ' ').trim()
  return Array.from(text).slice(0, 240).join('') || null
}

/** What the content script tells about a video. Pages cannot send it, but may trick it. */
export function playingFrom(message: unknown): Playing | null {
  const { video } = (message ?? {}) as { video?: Partial<Record<keyof Playing, unknown>> }
  if (typeof video !== 'object' || !video) return null
  const positive = (value: unknown) =>
    typeof value === 'number' && Number.isFinite(value) && value > 0 ? value : null
  const { url } = video
  const height = positive(video.height)
  return {
    url: typeof url === 'string' && isWebAddress(url) && url.length <= longestAddress ? url : null,
    seconds: positive(video.seconds),
    height: height && Math.round(height),
  }
}

/** The user has clicked the button on a video. */
export async function offerPlaying(
  playing: Playing,
  sender: chrome.runtime.MessageSender,
): Promise<void> {
  const { tab, frameId: frame = 0 } = sender
  if (tab?.id === undefined) return
  // An empty frame that a page fills by itself has no address.
  const page = isWebAddress(sender.url) ? sender.url : (tab.url ?? null)
  if (!isWebAddress(page)) return
  const { found } = await mediaOf(tab.id)
  if (playing.url && !found.some(({ url }) => url === playing.url)) {
    // Loaded before we were here, or out of the browser's own store.
    const kind = kindOf(playing.url, '', true) ?? 'video'
    const referrer = referrerFor(page, playing.url)
    const file = { url: playing.url, kind, referrer, origin: null, size: null, frame, at: 0 }
    found.push(file)
  }
  try {
    await offer({ tab, page, found: sorted(found, frame, playing.url), playing })
    await flash()
  } catch (error) {
    console.error(error)
    await alarm()
  }
}

/** The user has chosen the page or one of its files in the popup. */
export async function offerFrom(tab: chrome.tabs.Tab, file: Found | null): Promise<void> {
  const { found } = await mediaOf(tab.id!)
  await offer(
    file
      ? { tab, page: null, found: [file] }
      : { tab, page: tab.url!, found: sorted(found, 0, null) },
  )
}
