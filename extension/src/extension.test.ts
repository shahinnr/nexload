import { readFileSync } from 'node:fs'
import { expect, test, vi } from 'vitest'
import type { Rules } from './messages'

// Modules ask for the browser's functions as soon as they are loaded.
vi.hoisted(() => {
  const anything: unknown = new Proxy(() => anything, { get: () => anything })
  Object.assign(globalThis, { chrome: anything, FIREFOX: false, document: { getElementById: () => null } })
})

const { extension, hostOf, nameOf, referrerFor, wants } = await import('./rules')
const { Requests } = await import('./requests')
const { unique } = await import('./collect')
const { translate } = await import('./text')
const { categoryOf } = await import('./picker')

const rules: Rules = {
  enabled: true,
  types: ['zip', 'mp4'],
  minSize: 1000,
  excluded: ['example.com'],
  bypassKey: 'alt',
  categories: [{ id: 'video', name: null, types: ['mp4'] }],
}
const file = { name: 'a.ZIP', size: 5000, hosts: ['a.org'] }

test('downloads are chosen by type, size and site', () => {
  expect(wants(rules, file)).toBe(true)
  expect(wants(rules, { ...file, name: 'a.txt' })).toBe(false)
  expect(wants(rules, { ...file, name: null })).toBe(false)
  expect(wants({ ...rules, types: null }, { ...file, name: null })).toBe(true)
  expect(wants(rules, { ...file, size: 999 })).toBe(false)
  expect(wants(rules, { ...file, size: null })).toBe(true)
  expect(wants(rules, { ...file, hosts: ['a.org', 'dl.example.com'] })).toBe(false)
  expect(wants(rules, { ...file, hosts: ['notexample.com'] })).toBe(true)
  expect(wants({ ...rules, enabled: false }, file)).toBe(false)
})

test('names and hosts come out of addresses', () => {
  expect(nameOf('https://a.b/x/%D8%B3.zip?y=1#z')).toBe('س.zip')
  expect(nameOf('https://a.b/100%.zip')).toBe('100%.zip')
  expect(extension('archive.tar.GZ')).toBe('gz')
  expect(extension('README')).toBe('')
  expect(hostOf('https://A.b:8080/x')).toBe('a.b')
  expect(hostOf('blob:https://a.b/x')).toBeNull()
  expect(categoryOf(rules.categories, 'https://a.b/film.mp4?x')).toBe('video')
  expect(categoryOf(rules.categories, 'https://a.b/about')).toBe('pages')
})

test('other sites do not learn which page it was', () => {
  const page = 'https://a.b/secret?q=1#part'
  expect(referrerFor(page, 'https://a.b/f')).toBe('https://a.b/secret?q=1')
  expect(referrerFor(page, 'https://c.d/f')).toBe('https://a.b/')
  expect(referrerFor(page, 'http://a.b/f')).toBeNull()
  expect(referrerFor('about:blank', 'https://a.b/f')).toBeNull()
})

test('requests are forgotten', () => {
  const requests = new Requests()
  const seen = (at: number) => ({
    method: 'GET',
    cookies: null,
    authorization: null,
    referrer: null,
    size: null,
    answered: false,
    tab: 1,
    at,
  })
  requests.add('https://a/old', seen(0))
  requests.add('https://a/new', seen(100_000))
  expect(requests.get('https://a/old#x')).toBeDefined()
  requests.add('https://a/last', seen(200_000))
  expect(requests.get('https://a/old')).toBeUndefined()
  expect(requests.get('https://a/new')).toBeDefined()
  for (let i = 0; i < 200; i++) requests.add(`https://b/${i}`, seen(200_000))
  expect(requests.get('https://b/99')).toBeUndefined()
  expect(requests.get('https://b/199')).toBeDefined()
})

test('every link appears once, with a text', () => {
  const links = [
    { url: 'https://a/x', text: '' },
    { url: 'https://a/x#top', text: 'Film' },
    { url: 'mailto:me@a', text: 'Mail' },
    { url: 'javascript:void 0', text: 'Click' },
  ]
  expect(unique(links)).toEqual([{ url: 'https://a/x', text: 'Film' }])
})

const locale = (language: string) =>
  JSON.parse(readFileSync(`static/_locales/${language}/messages.json`, 'utf8')) as Record<
    string,
    { message: string }
  >

test('both languages say the same things', () => {
  const [en, fa] = [locale('en'), locale('fa')]
  expect(Object.keys(fa)).toEqual(Object.keys(en))
  const placeholders = (text: string) => [...text.matchAll(/\{\w+\}/g)].map(([match]) => match)
  for (const [key, { message }] of Object.entries(en)) {
    expect(placeholders(fa[key]!.message), key).toEqual(placeholders(message))
  }
  expect(translate(en)('picker.added', { count: '3' })).toBe('3 added')
})

test('all texts that pages and code use exist', () => {
  const known = locale('en')
  const files = ['static/popup.html', 'static/picker.html', 'src/menus.ts', 'src/picker.ts', 'src/popup.ts']
  for (const name of files) {
    const text = readFileSync(name, 'utf8')
    for (const [, key] of text.matchAll(/(?:data-(?:text|label|hint)="|\bt\(')([\w.]+)['"]/g)) {
      expect(known, `${key} in ${name}`).toHaveProperty(key!.replaceAll('.', '_'))
    }
  }
})
