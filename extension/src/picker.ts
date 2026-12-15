// The window for choosing among the links of a page.

import { AppError, withApp } from './app'
import type { Found } from './collect'
import { linkFrom } from './links'
import type { Category, Link } from './messages'
import { currentChoice, type Choice } from './pick'
import { extension, hostOf, nameOf } from './rules'
import { state } from './state'
import { preparePage, type Texts } from './text'

const get = <T extends HTMLElement>(id: string) => document.getElementById(id) as T

interface Row extends Found {
  name: string
  /** The program's category, or "pages" for everything else. */
  category: string
  box: HTMLInputElement
  element: HTMLElement
}

/** Cookies can make links long, so they go in several messages. */
const portion = 100
const pages = 'pages'

export function categoryOf(categories: Category[], url: string): string {
  const type = extension(nameOf(url))
  return categories.find((c) => type && c.types.includes(type))?.id ?? pages
}

let t: Texts
let number: (n: number) => string
let rows: Row[] = []
let shown = 'all'

function addRow(found: Found, categories: Category[]): Row {
  const category = categoryOf(categories, found.url)
  const element = document.createElement('label')
  const box = document.createElement('input')
  box.type = 'checkbox'
  box.checked = category !== pages
  const name = document.createElement('span')
  const title = nameOf(found.url) || hostOf(found.url)!
  name.textContent = category === pages && found.text ? found.text : title
  name.className = 'name'
  name.dir = 'auto'
  const address = document.createElement('span')
  address.textContent = found.url
  address.className = 'address'
  address.dir = 'ltr'
  element.title = found.url
  element.append(box, name, address)
  return { ...found, name: name.textContent!, category, box, element }
}

const isShown = (row: Row) => !row.element.hidden
const isChosen = (row: Row) => row.box.checked && isShown(row)

/** Hidden links are not downloaded: what you see is what you get. */
function update() {
  const words = get<HTMLInputElement>('search').value.toLowerCase().split(/\s+/).filter(Boolean)
  for (const row of rows) {
    const text = `${row.name} ${row.url}`.toLowerCase()
    const fits = shown === 'all' || row.category === shown
    row.element.hidden = !fits || !words.every((word) => text.includes(word))
  }
  const visible = rows.filter(isShown)
  const chosen = visible.filter((row) => row.box.checked).length
  const all = get<HTMLInputElement>('all')
  all.checked = chosen > 0 && chosen === visible.length
  all.indeterminate = chosen > 0 && chosen < visible.length
  all.disabled = visible.length === 0
  get('none').hidden = visible.length > 0
  const button = get<HTMLButtonElement>('download')
  button.disabled = chosen === 0
  button.textContent = t('picker.download', { count: number(chosen) })
}

function addFilters(categories: Category[]) {
  const name = (category: Category) => category.name ?? t(`category.${category.id}`)
  const filters = [
    { id: 'all', name: t('picker.all') },
    ...categories.map((category) => ({ id: category.id, name: name(category) })),
    { id: pages, name: t('picker.pages') },
  ]
  for (const filter of filters) {
    const count = rows.filter((row) => filter.id === 'all' || row.category === filter.id).length
    if (!count) continue
    const button = document.createElement('button')
    button.type = 'button'
    button.textContent = `${filter.name} ${number(count)}`
    button.setAttribute('aria-pressed', String(filter.id === shown))
    button.addEventListener('click', () => {
      shown = filter.id
      for (const other of get('filters').children) {
        other.setAttribute('aria-pressed', String(other === button))
      }
      update()
    })
    get('filters').append(button)
  }
}

async function download(choice: Choice) {
  const chosen = rows.filter(isChosen)
  const button = get<HTMLButtonElement>('download')
  const result = get('result')
  button.disabled = true
  result.textContent = t('picker.busy')
  result.dataset.kind = 'muted'
  const queue = Number(get<HTMLSelectElement>('queue').value) || null
  let [added, skipped] = [0, 0]
  try {
    await withApp(async (app) => {
      for (let i = 0; i < chosen.length; i += portion) {
        const part = chosen.slice(i, i + portion)
        const links: Link[] = await Promise.all(
          part.map((row) => linkFrom(row.url, choice.page, choice.store)),
        )
        const reply = await app.ask({ ask: 'batch', links, queue }, true)
        if (reply.answer !== 'added') continue
        added += reply.added
        skipped += reply.skipped
        // Not again if something goes wrong later.
        for (const row of part) row.box.checked = false
      }
    })
    const parts = [t('picker.added', { count: number(added) })]
    if (skipped) parts.push(t('picker.skipped', { count: number(skipped) }))
    result.textContent = parts.join(' · ')
    result.dataset.kind = 'good'
  } catch (error) {
    console.error(error)
    const reason = error instanceof AppError ? error.reason : 'internal'
    result.textContent = t(`popup.${reason}`)
    result.dataset.kind = 'bad'
  }
  update()
}

async function start() {
  ;({ t, number } = await preparePage())
  document.title = t('picker.title')
  const [choice, { status }] = [await currentChoice(), await state()]
  const categories = status?.rules.categories.filter((c) => c.types.length) ?? []
  rows = (choice?.links ?? []).map((found) => addRow(found, categories))
  get('page').textContent = hostOf(choice?.page) ?? ''
  get('list').append(...rows.map((row) => row.element))
  addFilters(categories)

  const queues = status?.queues ?? []
  for (const { id, name } of queues) {
    get('queue').append(new Option(name || t('picker.mainQueue'), String(id)))
  }
  get('queues').hidden = queues.length < 2

  get('list').addEventListener('change', update)
  get('search').addEventListener('input', update)
  get<HTMLInputElement>('all').addEventListener('change', (event) => {
    const { checked } = event.currentTarget as HTMLInputElement
    for (const row of rows.filter(isShown)) row.box.checked = checked
    update()
  })
  get('form').addEventListener('submit', (event) => {
    event.preventDefault()
    if (choice) void download(choice)
  })
  update()
  document.body.hidden = false
  get('search').focus()
}
if (document.getElementById('form')) void start()
