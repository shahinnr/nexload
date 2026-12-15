// Texts in the language of the program. The browser's own translation follows the browser,
// which is right for its list of extensions but not for our windows.

import { api } from './browser'
import { direction, folder, known, tag, type Language } from './languages'
import { state } from './state'

type Entries = Record<string, { message: string }>
export type Texts = (key: string, values?: Record<string, string>) => string

export async function currentLanguage(): Promise<Language> {
  const { status } = await state()
  return known(status?.language ?? api.i18n.getUILanguage())
}

export async function texts(): Promise<Texts> {
  const url = api.runtime.getURL(`_locales/${folder(await currentLanguage())}/messages.json`)
  return translate((await (await fetch(url)).json()) as Entries)
}

export function translate(entries: Entries): Texts {
  return (key, values = {}) => {
    // The browser allows no dots in these names.
    const text = entries[key.replaceAll('.', '_')]?.message
    if (text === undefined) console.error(`There is no text for ${key}`)
    return (text ?? key).replace(/\{(\w+)\}/g, (_, name: string) => values[name] ?? '')
  }
}

/** Prepares a page of ours: language, direction and all texts in it. */
export async function preparePage(): Promise<{ t: Texts; number: (n: number) => string }> {
  const [t, language] = [await texts(), await currentLanguage()]
  document.documentElement.lang = tag(language)
  document.documentElement.dir = direction(language)
  for (const element of document.querySelectorAll<HTMLElement>('[data-text]')) {
    element.textContent = t(element.dataset.text!)
  }
  for (const element of document.querySelectorAll<HTMLElement>('[data-label]')) {
    element.setAttribute('aria-label', t(element.dataset.label!))
  }
  for (const element of document.querySelectorAll<HTMLInputElement>('[data-hint]')) {
    element.placeholder = t(element.dataset.hint!)
  }
  const format = new Intl.NumberFormat(tag(language))
  return { t, number: (n) => format.format(n) }
}
