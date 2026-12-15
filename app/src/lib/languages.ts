// The languages of the program. To add one, see "Languages" in docs/ARCHITECTURE.md.

import ar from '../../locales/ar.json'
import de from '../../locales/de.json'
import en from '../../locales/en.json'
import es from '../../locales/es.json'
import fa from '../../locales/fa.json'
import fr from '../../locales/fr.json'
import hi from '../../locales/hi.json'
import pt from '../../locales/pt.json'
import ru from '../../locales/ru.json'
import zh from '../../locales/zh.json'

export type Key = keyof typeof en

interface Language {
  /** In the language itself, so that everybody finds their own. */
  name: string
  /** For the page and for the formats of the browser. */
  tag: string
  /** A missing text is a type error here. Some languages have more forms of plurals. */
  texts: Record<Key, string>
  rtl?: true
  /** The first day of the week, from 0 for Monday to 6 for Sunday. */
  firstDay: number
}

const language = (name: string, tag: string, texts: Record<Key, string>, firstDay = 0) =>
  ({ name, tag, texts, firstDay }) satisfies Language

export const languages = {
  en: language('English', 'en-US', en),
  fa: { ...language('فارسی', 'fa-IR', fa, 5), rtl: true },
  ar: { ...language('العربية', 'ar', ar, 5), rtl: true },
  de: language('Deutsch', 'de-DE', de),
  es: language('Español', 'es-ES', es),
  fr: language('Français', 'fr-FR', fr),
  hi: language('हिन्दी', 'hi-IN', hi, 6),
  pt: language('Português (Brasil)', 'pt-BR', pt, 6),
  ru: language('Русский', 'ru-RU', ru),
  zh: language('简体中文', 'zh-CN', zh),
} satisfies Record<string, Language>

export type Lang = keyof typeof languages
export const all = languages as Record<Lang, Language>
export const codes = Object.keys(languages) as Lang[]
