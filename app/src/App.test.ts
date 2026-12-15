// @vitest-environment happy-dom
// Uses the interface as a person would, on top of the made-up program in `lib/mock.ts`.
import { flushSync, mount } from 'svelte'
import { beforeAll, expect, test, vi } from 'vitest'
import App from './App.svelte'
import { api } from './lib/api'
import { store } from './lib/store.svelte'

const find = (text: string, root: ParentNode = document) =>
  [...root.querySelectorAll('button')].find(
    (b) => b.textContent.trim().startsWith(text) || b.ariaLabel === text,
  )
const click = (text: string, root?: ParentNode) => {
  const button = find(text, root)
  if (!button) throw new Error(`there is no button "${text}"`)
  button.click()
  flushSync()
}
const dialog = () => document.querySelector('dialog')
const names = () => store.visible.map((item) => item.info.name)

beforeAll(async () => {
  // happy-dom has no popovers.
  HTMLElement.prototype.showPopover = HTMLElement.prototype.hidePopover = () => {}
  await store.start()
  mount(App, { target: document.body })
  flushSync()
})

test('filters and search narrow the list', () => {
  click('Failed')
  expect(names()).toEqual(['dataset-images-part3.tar.gz'])
  click('All')
  store.search = 'PDF report'
  flushSync()
  expect(names()).toEqual(['annual-report-2026.pdf'])
  store.search = ''
})

test('selecting a range and more', () => {
  const ids = store.visible.map((item) => item.id)
  store.select(ids[1]!)
  store.select(ids[3]!, 'range')
  expect([...store.selected]).toEqual(ids.slice(1, 4))
  store.select(ids[2]!, 'toggle')
  expect(store.selected.size).toBe(2)
  expect(store.targets(ids[1]!)).toHaveLength(2)
  expect(store.targets(ids[5]!)).toEqual([ids[5]])
})

test('removing a download', async () => {
  const item = store.visible.find((i) => i.info.name === 'backup.7z')!
  store.panel = { name: 'remove', ids: [item.id] }
  flushSync()
  dialog()!.querySelector('form')!.dispatchEvent(new SubmitEvent('submit', { cancelable: true }))
  await vi.waitFor(() => expect(names()).not.toContain('backup.7z'))
  flushSync()
  expect(dialog()).toBeNull()
})

test('a queue shows its order, and a download can jump it', async () => {
  const first = store.list.find((i) => i.info.name === 'course-part-1.mp4')!
  store.show('queue:2')
  expect(names()).toEqual(['course-part-2.mp4', 'course-part-1.mp4'])
  await store.run(() => api.setPlace([first.id], true))
  expect(names()).toEqual(['course-part-1.mp4', 'course-part-2.mp4'])
  // Without its queue, there is nothing to show.
  await store.run(() => api.removeQueue(2))
  expect(store.filter).toBe('all')
  expect(first.info.queue).toBe(1)
})

test('the history can be narrowed down before it is cleared', async () => {
  store.show('completed')
  store.historyCategory = 'documents'
  flushSync()
  expect(names()).toEqual(['annual-report-2026.pdf', 'گزارش سالانه ۱۴۰۵.docx'])
  store.historyPeriod = 'day'
  expect(names().length).toBeLessThan(2)
  store.historyPeriod = 'any'
  flushSync()
  click('Clear list')
  dialog()!.querySelector('form')!.dispatchEvent(new SubmitEvent('submit', { cancelable: true }))
  await vi.waitFor(() => expect(names()).toEqual([]))
  store.historyCategory = ''
  expect(names()).toContain('Persian Lofi Mix.flac')
  store.show('all')
  flushSync()
})

test('a link that is there already needs an answer', async () => {
  const before = store.list.length
  store.panel = { name: 'add', url: 'https://files.example.com/tutorial.mkv' }
  flushSync()
  click('Download', dialog()!)
  await vi.waitFor(() => expect(find('Keep both', dialog()!)).toBeDefined())
  expect(store.list).toHaveLength(before)
  click('Keep both', dialog()!)
  await vi.waitFor(() => expect(store.list).toHaveLength(before + 1))
  await vi.waitFor(() => expect(dialog()).toBeNull())
})

test('one link opens the usual dialog and several the other one', async () => {
  expect(await store.addText('nothing here')).toBe(false)
  expect(await store.addText('see https://a.example/1.zip')).toBe(true)
  expect(store.panel).toEqual({ name: 'add', url: 'https://a.example/1.zip' })
  await store.addText('https://a.example/1.zip https://a.example/2.zip')
  expect(store.panel?.name).toBe('batch')
  flushSync()
  await vi.waitFor(() => expect(dialog()!.textContent).toContain('2 links'))
  store.panel = null
  flushSync()
})

test('a change of the language reaches everything', async () => {
  await store.saveSettings({ language: 'fa' })
  flushSync()
  expect(document.documentElement.dir).toBe('rtl')
  expect(find('تنظیمات')).toBeDefined()
  await store.saveSettings({ language: 'en' })
})

test('a setting that is refused is explained', async () => {
  expect(await store.saveSettings({ proxyMode: 'manual', proxyUrl: 'nonsense' })).toBe(false)
  expect(store.toasts.at(-1)?.kind).toBe('bad')
  expect(store.settings.proxyMode).toBe('system')
})

test('a new link from the browser closes the dialog that waits for it', async () => {
  const item = store.list.find((i) => i.info.error?.kind === 'link_expired')!
  store.panel = { name: 'refresh', id: item.id }
  flushSync()
  await vi.waitFor(() => expect(find('Open the page', dialog()!)).toBeDefined())
  click('Open the page', dialog()!)
  expect(dialog()!.textContent).toContain('Waiting for your browser')
  await vi.waitFor(() => expect(dialog()).toBeNull(), 3000)
  expect(item.info.state).toBe('active')
})
