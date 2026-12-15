// Runs in the background. All listeners are added right at the start: otherwise the browser
// would not start this script again for their events.

import { withApp } from './app'
import { api, isFirefox } from './browser'
import { setBypass } from './bypass'
import { refreshIcon } from './icon'
import { watchDownloads } from './intercept'
import { offerPlaying, playingFrom, watchMedia } from './media'
import { createMenus, watchMenus } from './menus'
import { watchRequests } from './requests'
import { onChange, remember } from './state'
import { currentLanguage, texts } from './text'

watchRequests()
watchDownloads()
watchMedia()
watchMenus()

api.runtime.onMessage.addListener((message, sender) => {
  if (sender.id !== api.runtime.id) return
  if (message === 'bypass') return void setBypass()
  const playing = playingFrom(message)
  if (playing) void offerPlaying(playing, sender)
})

let language: string | undefined
onChange((change) => {
  if ('paused' in change) void refreshIcon()
  if (change.status && change.status.language !== language) {
    language = change.status.language
    void translate()
  }
})

async function translate() {
  const t = await texts()
  const language = await currentLanguage()
  await remember({ labels: { language, download: t('video.download'), hide: t('video.hide') } })
  await createMenus()
}

/** Lets the program know that we are here, if it is running, and learns its settings. */
async function greet() {
  await refreshIcon()
  await translate()
  const extension = api.runtime.getManifest().version
  await withApp((app) => app.ask({ ask: 'hello', extension }, false)).catch((error) =>
    console.info('The program is not there now.', error),
  )
}
api.runtime.onStartup.addListener(() => void greet())
api.runtime.onInstalled.addListener(({ reason }) => {
  void greet()
  if (reason === 'install' && !isFirefox) void workInOpenPages()
})

/** Firefox does this itself. In Chrome, pages that are open already know nothing of us. */
async function workInOpenPages() {
  const tabs = await api.tabs.query({ url: ['http://*/*', 'https://*/*'] })
  for (const { id } of tabs) {
    if (id === undefined) continue
    const target = { tabId: id, allFrames: true }
    // Some pages are closed to extensions, such as the browser's store.
    await api.scripting.executeScript({ target, files: ['content.js'] }).catch(() => {})
  }
}
