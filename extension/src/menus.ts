// The entries in the browser's context menu.

import { withApp } from './app'
import { api } from './browser'
import { collect } from './collect'
import { alarm, flash } from './icon'
import { cookieStore, linkFrom } from './links'
import { openPicker } from './pick'
import { texts } from './text'

const web = ['http://*/*', 'https://*/*']

export async function createMenus(): Promise<void> {
  const t = await texts()
  await api.contextMenus.removeAll()
  api.contextMenus.create({
    id: 'link',
    title: t('menu.link'),
    contexts: ['link', 'image', 'video', 'audio'],
    targetUrlPatterns: web,
  })
  api.contextMenus.create({
    id: 'all',
    title: t('menu.all'),
    contexts: ['page', 'frame', 'selection'],
    documentUrlPatterns: web,
  })
}

/** Must be called while the background script starts, so that events can wake it. */
export function watchMenus(): void {
  api.contextMenus.onClicked.addListener((info, tab) => {
    const work = info.menuItemId === 'all' ? pickFrom(tab) : download(info, tab)
    work.catch(async (error) => {
      console.error(error)
      await alarm()
    })
  })
}

async function download(info: chrome.contextMenus.OnClickData, tab?: chrome.tabs.Tab) {
  const url = info.linkUrl ?? info.srcUrl
  if (!url) return
  const page = info.frameUrl ?? info.pageUrl ?? null
  const link = await linkFrom(url, page, await cookieStore(tab ?? null))
  await withApp((app) => app.ask({ ask: 'download', link }, true))
  await flash()
}

export async function pickFrom(tab?: chrome.tabs.Tab): Promise<void> {
  if (tab?.id === undefined) return
  const links = await collect(tab.id)
  await openPicker({ links, page: tab.url ?? null, store: await cookieStore(tab) })
}
