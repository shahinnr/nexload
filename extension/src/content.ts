// Runs in every page, so it does as little as possible: it tells the background script when
// a link is clicked while the key is held that leaves a download to the browser, and it
// shows a button on videos.

import { api, isFirefox } from './browser'
import type { BypassKey, Status } from './messages'
import { watchVideos } from './video'

let key: BypassKey = 'alt'
const follow = (status: unknown) => {
  key = (status as Status | null | undefined)?.rules.bypassKey ?? key
}
void api.storage.local.get('status').then(({ status }) => follow(status))
api.storage.onChanged.addListener((changes) => follow(changes.status?.newValue))

function notice(event: MouseEvent | KeyboardEvent) {
  const held = { alt: event.altKey, ctrl: event.ctrlKey, shift: event.shiftKey, none: false }
  if (!event.isTrusted || !held[key]) return
  if (event instanceof KeyboardEvent && event.key !== 'Enter') return
  // Fails after the extension was updated, until the page is loaded again.
  api.runtime.sendMessage('bypass').catch(() => {})
}

// Before the page can do anything about the click.
window.addEventListener('mousedown', notice, { capture: true, passive: true })
window.addEventListener('keydown', notice, { capture: true, passive: true })

if (isFirefox) {
  // Firefox does nothing when a link is clicked while Alt is held, so click again without it.
  window.addEventListener('click', (event) => {
    if (!event.isTrusted || event.defaultPrevented || key !== 'alt' || !event.altKey) return
    const target = event.composedPath()[0]
    const link = target instanceof Element && target.closest<HTMLElement>('a[href]')
    if (!link) return
    event.preventDefault()
    link.click()
  })
}

watchVideos()
