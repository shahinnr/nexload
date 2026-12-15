// What opens from the button in the toolbar.

import { AppError, withApp } from './app'
import { api, fromChromeStore, homepage } from './browser'
import { tag } from './languages'
import type { Ask, Reason } from './messages'
import { mediaOf, offerFrom, type Found } from './media'
import { pickFrom } from './menus'
import { hostOf, isExcluded, mayOfferVideos, nameOf } from './rules'
import { remember, state } from './state'
import { currentLanguage, preparePage, type Texts } from './text'

const get = <T extends HTMLElement>(id: string) => document.getElementById(id) as T
const everywhere = { origins: ['<all_urls>'] }

let t: Texts
let host: string | null = null
let tab: chrome.tabs.Tab | undefined
/** Why the program does not answer. */
let problem: Reason | null = null

async function show() {
  const { status, paused } = await state()
  const line = get('state')
  const off = status && !status.rules.enabled
  line.textContent = t(problem ? `popup.${problem}` : off ? 'popup.disabled' : 'popup.connected')
  line.dataset.kind =
    problem === 'notRunning' || (!problem && off) ? 'muted' : problem ? 'bad' : 'good'

  const catching = get<HTMLInputElement>('catch')
  catching.checked = !paused && !off
  catching.disabled = !!off
  get('site').hidden = !host || !status
  if (host && status) {
    const site = get<HTMLInputElement>('onsite')
    site.checked = catching.checked && !isExcluded(status.rules, host)
    site.disabled = !catching.checked
    get('host').textContent = host
  }
  get('pick').hidden = !host
  get('media').hidden = !host || !status || !mayOfferVideos(host, fromChromeStore)
  get('get').hidden = problem !== 'notInstalled' || !homepage
  get('access').hidden = await api.permissions.contains(everywhere)
}

/** Does something with the program and shows how it went. */
async function attempt(work: () => Promise<unknown>): Promise<boolean> {
  try {
    await work()
    problem = null
  } catch (error) {
    problem = error instanceof AppError ? error.reason : 'internal'
  }
  await show()
  return !problem
}

const tell = (ask: Ask, wake: boolean) => attempt(() => withApp((app) => app.ask(ask, wake)))

/** Playlists first: they have all the qualities. */
async function showMedia() {
  if (tab?.id === undefined) return
  const { found } = await mediaOf(tab.id)
  const language = await currentLanguage()
  const megabytes = new Intl.NumberFormat(tag(language), {
    style: 'unit',
    unit: 'megabyte',
    maximumFractionDigits: 1,
  })
  const row = (file: Found) => {
    const name = document.createElement('bdi')
    name.textContent = nameOf(file.url) || hostOf(file.url)
    const about = document.createElement('small')
    const size = file.size === null ? '' : ` · ${megabytes.format(file.size / 1024 / 1024)}`
    about.textContent = t(`media.${file.kind}`) + size
    const button = document.createElement('button')
    button.title = file.url
    button.append(name, about)
    button.addEventListener('click', () => void offer(file))
    const item = document.createElement('li')
    item.append(button)
    return item
  }
  const streams = found.filter(({ kind }) => kind === 'stream')
  const files = found.filter(({ kind }) => kind !== 'stream')
  get('found').replaceChildren(...[...streams, ...files].map(row))
  get('found').hidden = !found.length
}

async function offer(file: Found | null) {
  if (await attempt(() => offerFrom(tab!, file))) close()
}
get('video').addEventListener('click', () => void offer(null))

get<HTMLInputElement>('catch').addEventListener('change', async (event) => {
  await remember({ paused: !(event.currentTarget as HTMLInputElement).checked })
  await show()
})
get<HTMLInputElement>('onsite').addEventListener('change', (event) => {
  const excluded = !(event.currentTarget as HTMLInputElement).checked
  void tell({ ask: 'excludeSite', site: host!, excluded }, true)
})
get('pick').addEventListener('click', async () => {
  try {
    await pickFrom(tab)
    close()
  } catch (error) {
    // The browser's own pages and its store are closed to extensions.
    console.warn(error)
    get('state').textContent = t('popup.closedPage')
    get('state').dataset.kind = 'bad'
  }
})
get('open').addEventListener('click', async () => {
  if (await tell({ ask: 'open' }, true)) close()
})
get('get').addEventListener('click', async () => {
  await api.tabs.create({ url: homepage })
  close()
})
get('access').addEventListener('click', async () => {
  await api.permissions.request(everywhere)
  await show()
})

async function start() {
  ;({ t } = await preparePage())
  ;[tab] = await api.tabs.query({ active: true, currentWindow: true })
  host = hostOf(tab?.url)
  await show()
  await showMedia()
  document.body.hidden = false
  await tell({ ask: 'hello', extension: api.runtime.getManifest().version }, false)
}
void start()
