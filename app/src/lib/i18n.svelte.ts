// Translations and everything else that depends on the language.

import en from '../../locales/en.json'
import fa from '../../locales/fa.json'

export type Key = keyof typeof en
export type Lang = 'en' | 'fa'

// A missing Persian text is a type error here.
const texts: Record<Lang, Record<Key, string>> = { en, fa }
const locales: Record<Lang, string> = { en: 'en-US', fa: 'fa-IR' }

let current = $state<Lang>('en')

export function language(): Lang {
  return current
}

export function setLanguage(lang: Lang) {
  current = lang
  document.documentElement.lang = lang
  document.documentElement.dir = lang === 'fa' ? 'rtl' : 'ltr'
}

/** Names and addresses keep their own direction inside a sentence. */
const [isolateStart, isolateEnd] = [String.fromCharCode(0x2068), String.fromCharCode(0x2069)]

export function t(key: Key, values: Record<string, string | number> = {}): string {
  return texts[current][key].replace(/\{(\w+)\}/g, (whole, name: string) => {
    const value = values[name]
    if (value === undefined) return whole
    if (typeof value === 'number') return number(value)
    return isolateStart + value + isolateEnd
  })
}

/** For keys that come from the program, such as error kinds. */
export function has(key: string): key is Key {
  return key in en
}

/** Picks between `key.one` and `key.other`. */
export function plural(key: 'list.count' | 'remove.title', count: number): string {
  return t(`${key}.${count === 1 ? 'one' : 'other'}`, { count })
}

const numberFormats = new Map<string, Intl.NumberFormat>()

export function number(value: number, digits = 0, fixed = false): string {
  const key = `${current}${digits}${fixed}`
  let format = numberFormats.get(key)
  if (!format) {
    format = new Intl.NumberFormat(locales[current], {
      maximumFractionDigits: digits,
      minimumFractionDigits: fixed ? digits : 0,
    })
    numberFormats.set(key, format)
  }
  return format.format(value)
}

export function percent(fraction: number): string {
  // Never claims 100% before everything is there.
  const value = Math.floor(fraction * 1000) / 10
  const text = number(value, 1, true)
  return current === 'fa' ? `${text}٪` : `${text}%`
}

const units: Key[] = ['unit.bytes', 'unit.kb', 'unit.mb', 'unit.gb', 'unit.tb']

/** `fixed` keeps the width of changing numbers steady; without it, 5 MB is not "5.00 MB". */
export function size(bytes: number, fixed = true): string {
  let unit = 0
  while (bytes >= 1000 && unit < units.length - 1) {
    bytes /= 1024
    unit++
  }
  const digits = unit === 0 ? 0 : bytes < 10 ? 2 : bytes < 100 ? 1 : 0
  return t(units[unit]!).replace('{value}', number(bytes, digits, fixed))
}

export function speed(bytesPerSecond: number, fixed = true): string {
  return t('unit.perSecond').replace('{size}', size(bytesPerSecond, fixed))
}

export function duration(seconds: number): string {
  seconds = Math.round(seconds)
  const [d, h, m, s] = [
    Math.floor(seconds / 86400),
    Math.floor(seconds / 3600) % 24,
    Math.floor(seconds / 60) % 60,
    seconds % 60,
  ]
  if (d) return t('time.days', { d, h })
  if (h) return t('time.hours', { h, m })
  if (m) return t('time.minutes', { m, s })
  return t('time.seconds', { s })
}

export function dateTime(milliseconds: number): string {
  return new Intl.DateTimeFormat(locales[current], {
    dateStyle: 'medium',
    timeStyle: 'short',
  }).format(milliseconds)
}

export function clock(milliseconds: number): string {
  return new Intl.DateTimeFormat(locales[current], { timeStyle: 'medium' }).format(milliseconds)
}
