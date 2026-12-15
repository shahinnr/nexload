import type { Category } from './types'

/** The category for files that fit no other. The program makes sure that it is there. */
export const OTHER = 'other'

export function extension(name: string): string {
  const dot = name.lastIndexOf('.')
  return dot < 0 ? '' : name.slice(dot + 1).toLowerCase()
}

/** The first category with an extension gets its files. */
export function byExtension(categories: Category[]): Map<string, string> {
  const found = new Map<string, string>()
  for (const { id, extensions } of categories) {
    for (const extension of extensions.map((e) => e.toLowerCase())) {
      if (!found.has(extension)) found.set(extension, id)
    }
  }
  return found
}

/** A folder below another one, unless it is a full path itself. */
export function join(base: string, folder: string): string {
  if (!folder) return base
  return /^([a-z]:|[\\/])/i.test(folder) ? folder : `${base.replace(/[\\/]+$/, '')}\\${folder}`
}

export function host(url: string): string {
  try {
    return new URL(url).host
  } catch {
    return url
  }
}

/** File types as people write them: "*.zip, .RAR 7z". */
export const parseTypes = (text: string) => [
  ...new Set(text.toLowerCase().split(/[\s,;.*]+/).filter(Boolean)),
]

/** Sites as people write them, which may be whole addresses. */
export function parseSites(text: string): string[] {
  const sites = text.split(/[\s,;]+/).flatMap((word) => {
    const url = word.includes('://') ? word : `http://${word}`
    if (!word || !URL.canParse(url)) return []
    // With the main site, its subdomains are excluded too.
    return new URL(url).hostname.replace(/^www\./, '') || []
  })
  return [...new Set(sites)]
}
