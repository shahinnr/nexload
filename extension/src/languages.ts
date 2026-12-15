// The languages of the program, and where the browser wants their texts to be.

const folders = {
  en: 'en',
  fa: 'fa',
  ar: 'ar',
  de: 'de',
  es: 'es',
  fr: 'fr',
  hi: 'hi',
  pt: 'pt_BR',
  ru: 'ru',
  zh: 'zh_CN',
}

export type Language = keyof typeof folders
export const languages = Object.keys(folders) as Language[]

/** English for what we do not know, such as "pl" or a language of a newer program. */
export function known(tag: string): Language {
  const code = tag.split(/[-_]/)[0]!
  return code in folders ? (code as Language) : 'en'
}

export const folder = (language: Language) => folders[language]

/** What the page and the formats of the browser call it. */
export const tag = (language: Language) =>
  // The Arabic texts have European digits, which are common there too.
  language === 'ar' ? 'ar-u-nu-latn' : folders[language].replace('_', '-')

export const direction = (language: Language) =>
  language === 'fa' || language === 'ar' ? 'rtl' : 'ltr'
