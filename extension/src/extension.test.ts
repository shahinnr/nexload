import { readFileSync } from 'node:fs'
import { expect, test, vi } from 'vitest'
import type { Language } from './languages'
import type { Found } from './media'
import type { Rules } from './messages'

// Modules ask for the browser's functions as soon as they are loaded.
vi.hoisted(() => {
  const anything: unknown = new Proxy(() => anything, { get: () => anything })
  Object.assign(globalThis, { chrome: anything, FIREFOX: false, CHROME_STORE: false, HOMEPAGE: '', document: { getElementById: () => null } })
})

const { extension, hostOf, mayOfferVideos, nameOf, referrerFor, wants } = await import('./rules')
const { Requests } = await import('./requests')
const { unique } = await import('./collect')
const { translate } = await import('./text')
const { folder, known, languages } = await import('./languages')
const media = await import('./media')
const { categoryOf } = await import('./picker')

const rules: Rules = {
  enabled: true,
  types: ['zip', 'mp4'],
  minSize: 1000,
  excluded: ['example.com'],
  bypassKey: 'alt',
  videoButton: true,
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

test('only playlists and files of players are media', () => {
  const { kindOf } = media
  expect(kindOf('https://a.b/x?y=1', 'application/vnd.apple.mpegurl', false)).toBe('stream')
  expect(kindOf('https://a.b/x/master.M3U8?y', 'text/plain', false)).toBe('stream')
  expect(kindOf('https://a.b/x', 'application/dash+xml; charset=utf-8', false)).toBe('stream')
  expect(kindOf('https://a.b/x.mp4', 'video/mp4', false)).toBeNull()
  expect(kindOf('https://a.b/x', 'video/mp4', true)).toBe('video')
  expect(kindOf('https://a.b/x.webm', 'application/octet-stream', true)).toBe('video')
  expect(kindOf('https://a.b/x', 'audio/mpeg', true)).toBe('audio')
  expect(kindOf('https://a.b/7.ts', 'video/mp2t', true)).toBeNull()
})

test('media belong to a page', () => {
  const file = (url: string, at: number, more: Partial<Found> = {}): Found => ({
    url,
    kind: 'stream',
    referrer: null,
    origin: null,
    size: null,
    frame: 0,
    at,
    ...more,
  })
  const tab = { page: 'https://a.b/1', found: [file('old', 0), file('new', 9000)] }
  expect(media.withFound(tab, file('old', 1))).toBeNull()
  expect(media.withFound(tab, file('third', 1))?.found).toHaveLength(3)
  expect(media.movedTo(tab, 'https://a.b/1#part', 10_000)).toBeNull()
  const moved = media.movedTo(tab, 'https://a.b/2#x', 10_000)
  expect(moved).toEqual({ page: 'https://a.b/2', found: [tab.found[1]] })

  const all = [
    file('mp4', 1, { kind: 'video' }),
    file('second', 3),
    file('first', 2),
    file('elsewhere', 0, { frame: 5 }),
    file('playing', 4, { kind: 'video', frame: 5 }),
  ]
  const names = media.sorted(all, 0, 'playing').map(({ url }) => url)
  expect(names).toEqual(['playing', 'first', 'second', 'mp4', 'elsewhere'])
})

test('what pages say about videos is checked', () => {
  const { playingFrom, clean } = media
  expect(playingFrom('bypass')).toBeNull()
  expect(playingFrom({ video: { url: 'blob:https://a.b/1', seconds: NaN, height: 719.6 } })).toEqual(
    { url: null, seconds: null, height: 720 },
  )
  expect(playingFrom({ video: { url: 'https://a.b/1', seconds: 5 } })?.url).toBe('https://a.b/1')
  expect(clean(' a\r\nb ')).toBe('a b')
  expect(clean('')).toBeNull()
  expect(Buffer.byteLength(clean('😀'.repeat(999))!)).toBeLessThan(1000)
})

test('only the edition for the stores leaves out what they forbid', () => {
  expect(mayOfferVideos('www.youtube.com', false)).toBe(true)
  expect(mayOfferVideos('www.youtube.com', true)).toBe(false)
  expect(mayOfferVideos('youtu.be', true)).toBe(false)
  expect(mayOfferVideos('notyoutube.com', true)).toBe(true)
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

const locale = (language: Language) =>
  JSON.parse(readFileSync(`static/_locales/${folder(language)}/messages.json`, 'utf8')) as Record<
    string,
    { message: string }
  >

test('all languages say the same things', () => {
  const en = locale('en')
  const placeholders = (text: string) => [...text.matchAll(/\{\w+\}/g)].map(([match]) => match)
  for (const language of languages) {
    const texts = locale(language)
    expect(Object.keys(texts)).toEqual(Object.keys(en))
    for (const [key, { message }] of Object.entries(en)) {
      expect(placeholders(texts[key]!.message), `${language} ${key}`).toEqual(placeholders(message))
    }
    // The limits of the browser and of its store.
    expect(texts['name']!.message.length, language).toBeLessThanOrEqual(75)
    expect(texts['description']!.message.length, language).toBeLessThanOrEqual(132)
  }
  expect([known('pt-PT'), known('zh_TW'), known('pl')]).toEqual(['pt', 'zh', 'en'])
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
