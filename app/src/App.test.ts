// @vitest-environment happy-dom
// Uses the interface as a person would, on top of the made-up program in `lib/mock.ts`.
import { flushSync, mount } from 'svelte'
import { beforeAll, expect, test, vi } from 'vitest'
import App from './App.svelte'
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
