// Remembers for a short time what the browser has just asked servers for. A download that
// begins now is one of these requests, and only here we see its cookies, its login and
// whether it was a form.

import { api, isFirefox } from './browser'

export interface Seen {
  method: string
  cookies: string | null
  authorization: string | null
  referrer: string | null
  size: number | null
  /** The server has answered, so `size` is as good as it gets. */
  answered: boolean
  tab: number
  at: number
}

const longest = 2 * 60 * 1000
const most = 100

export class Requests {
  private seen = new Map<string, Seen>()

  add(url: string, request: Seen) {
    // The newest last.
    this.seen.delete(url)
    this.seen.set(url, request)
    for (const [old, { at }] of this.seen) {
      if (this.seen.size <= most && request.at - at < longest) break
      this.seen.delete(old)
    }
  }

  get(url: string): Seen | undefined {
    return this.seen.get(withoutFragment(url))
  }
}

/** Firefox may report a download before it passes on the answer that began it. */
export async function settled(request: Seen): Promise<void> {
  for (let i = 0; i < 20 && !request.answered; i++) {
    await new Promise((done) => setTimeout(done, 25))
  }
}

const withoutFragment = (url: string) => url.split('#', 1)[0]!

export const requests = new Requests()

const filter: chrome.webRequest.RequestFilter = {
  urls: ['http://*/*', 'https://*/*'],
  // Files that a page loads for itself are none of our business.
  types: ['main_frame', 'sub_frame', 'other'],
}

/** Must be called while the background script starts, so that events can wake it. */
export function watchRequests(): void {
  api.webRequest.onSendHeaders.addListener(
    (details) => {
      const header = (name: string) =>
        details.requestHeaders?.find((h) => h.name.toLowerCase() === name)?.value ?? null
      requests.add(withoutFragment(details.url), {
        method: details.method,
        cookies: header('cookie'),
        authorization: header('authorization'),
        referrer: header('referer'),
        size: null,
        answered: false,
        tab: details.tabId,
        at: Date.now(),
      })
    },
    filter,
    // Chrome hides cookies unless asked; Firefox does not know the question.
    isFirefox ? ['requestHeaders'] : ['requestHeaders', 'extraHeaders'],
  )
  api.webRequest.onHeadersReceived.addListener(
    (details) => {
      const request = requests.get(details.url)
      const header = (name: string) =>
        details.responseHeaders?.find((h) => h.name.toLowerCase() === name)?.value
      const length = header('content-length')
      if (request) {
        if (length && !header('content-encoding')) request.size = Number(length)
        request.answered = true
      }
      return undefined
    },
    filter,
    ['responseHeaders'],
  )
}
