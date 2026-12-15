// What opens from the button in the toolbar.

import { AppError, withApp } from './app'
import { api } from './browser'
import type { Ask, Reason } from './messages'
import { pickFrom } from './menus'
import { hostOf, isExcluded } from './rules'
import { remember, state } from './state'
import { preparePage, type Texts } from './text'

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
  get('access').hidden = await api.permissions.contains(everywhere)
}

/** Asks the program something and shows how it went. */
async function tell(ask: Ask, wake: boolean): Promise<boolean> {
  try {
    await withApp((app) => app.ask(ask, wake))
    problem = null
  } catch (error) {
    problem = error instanceof AppError ? error.reason : 'internal'
  }
  await show()
  return !problem
}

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
get('access').addEventListener('click', async () => {
  await api.permissions.request(everywhere)
  await show()
})

async function start() {
  ;({ t } = await preparePage())
  ;[tab] = await api.tabs.query({ active: true, currentWindow: true })
  host = hostOf(tab?.url)
  await show()
  document.body.hidden = false
  await tell({ ask: 'hello', extension: api.runtime.getManifest().version }, false)
}
void start()
