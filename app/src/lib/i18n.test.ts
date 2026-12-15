// @vitest-environment happy-dom
import { beforeEach, expect, test } from 'vitest'
import { dateTime, duration, percent, plural, setLanguage, size, speed, t } from './i18n.svelte'
import { all, codes, type Key } from './languages'

const placeholders = (text: string) => [...text.matchAll(/\{\w+\}/g)].map(String).sort()

beforeEach(() => setLanguage('en'))

test('all languages have the same texts with the same placeholders', () => {
  const en = all.en.texts
  for (const code of codes) {
    const texts = all[code].texts as Record<string, string>
    const missing = Object.keys(en).filter((key) => !texts[key]?.trim())
    expect(missing, code).toEqual([])
    for (const [key, text] of Object.entries(texts)) {
      // Only forms of plurals may be in one language and not in another.
      const same = key in en ? en[key as Key] : en[key.replace(/\.\w+$/, '.other') as Key]
      // "One" is also the form for 21 in some languages, so it may have the number.
      if (!key.endsWith('.one')) expect(placeholders(text), `${code} ${key}`).toEqual(placeholders(same))
    }
  }
})

test('numbers choose the form of a word', () => {
  const forms = (counts: number[]) => counts.map((n) => plural('list.count', n))
  setLanguage('ru')
  expect(forms([1, 3, 5, 21])).toEqual(['1 загрузка', '3 загрузки', '5 загрузок', '21 загрузка'])
  setLanguage('ar')
  expect(new Set(forms([1, 2, 3, 11, 100])).size).toBe(5)
  setLanguage('zh')
  expect(forms([1, 2])).toEqual(['1 个下载', '2 个下载'])
})

test('every language can show sizes, shares and dates', () => {
  for (const code of codes) {
    setLanguage(code)
    for (const text of [size(1536), percent(0.5), duration(90), dateTime(0)]) {
      expect(text, code).not.toMatch(/undefined|\{|Invalid/)
    }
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
