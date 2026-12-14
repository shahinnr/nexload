// @vitest-environment happy-dom
import { beforeEach, expect, test } from 'vitest'
import en from '../../locales/en.json'
import fa from '../../locales/fa.json'
import { duration, percent, setLanguage, size, speed, t } from './i18n.svelte'

const placeholders = (text: string) => [...text.matchAll(/\{\w+\}/g)].map(String).sort()

beforeEach(() => setLanguage('en'))

test('both languages have the same texts with the same placeholders', () => {
  expect(Object.keys(fa).sort()).toEqual(Object.keys(en).sort())
  for (const [key, text] of Object.entries(en)) {
    expect(placeholders(fa[key as keyof typeof fa]), key).toEqual(placeholders(text))
  }
})

test('sizes keep three digits', () => {
  expect([0, 999, 1536, 15 * 1024, 734 << 20, 5.5 * 2 ** 30].map((n) => size(n))).toEqual([
    '0 B',
    '999 B',
    '1.50 KB',
    '15.0 KB',
    '734 MB',
    '5.50 GB',
  ])
  expect(speed(5 << 20, false)).toBe('5 MB/s')
})

test('nothing is complete before it is complete', () => {
  expect(percent(0.99999)).toBe('99.9%')
  expect(percent(1)).toBe('100.0%')
})

test('durations use the two largest units', () => {
  expect([duration(59.6), duration(3 * 3600 + 120)]).toEqual([
    t('time.minutes', { m: 1, s: 0 }),
    t('time.hours', { h: 3, m: 2 }),
  ])
})

test('Persian uses its own digits and direction', () => {
  setLanguage('fa')
  expect(document.documentElement.dir).toBe('rtl')
  expect(size(1536)).toContain('۱٫۵۰')
  expect(percent(0.5)).toBe('۵۰٫۰٪')
})
