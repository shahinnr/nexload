// Finds the links of a page.

import { api } from './browser'

export interface Found {
  url: string
  /** What the page shows for the link. */
  text: string
}

const most = 5000

/** Runs inside the page, so it cannot use anything from outside of itself. */
function search(most: number): { selected: boolean; links: { url: string; text: string }[] } {
  const selection = getSelection()
  const elements = [
    ...document.querySelectorAll<HTMLElement>('a[href], area[href], video, audio, source[src]'),
  ]
  const chosen =
    selection && !selection.isCollapsed
      ? elements.filter((element) => selection.containsNode(element, true))
      : []
  const links = (chosen.length ? chosen : elements).slice(0, most).map((element) => ({
    // The address of an SVG link is not a text, and those lead nowhere interesting.
    url: String((element as HTMLAnchorElement).href ?? (element as HTMLMediaElement).src),
    text: (element.innerText ?? '').trim().replace(/\s+/g, ' ').slice(0, 200),
  }))
  return { selected: chosen.length > 0, links }
}

/** Links in all frames, or only the selected ones if there is a selection with links. */
export async function collect(tabId: number): Promise<Found[]> {
  const target = { tabId, allFrames: true }
  const results = await api.scripting.executeScript({ target, func: search, args: [most] })
  const frames = results.map(({ result }) => result).filter((result) => !!result)
  const selected = frames.filter((frame) => frame.selected)
  return unique((selected.length ? selected : frames).flatMap((frame) => frame.links))
}

/** Only web addresses, each once, with the first text that says something. */
export function unique(links: Found[]): Found[] {
  const found = new Map<string, Found>()
  for (const { url, text } of links) {
    if (!/^https?:\/\//i.test(url) || !URL.canParse(url)) continue
    const address = url.split('#', 1)[0]!
    const known = found.get(address)
    if (!known) found.set(address, { url: address, text })
    else known.text ||= text
  }
  return [...found.values()].slice(0, most)
}
