// Passes the links of a page to the window where the user chooses among them.

import { api } from './browser'
import type { Found } from './collect'

export interface Choice {
  links: Found[]
  page: string | null
  store: string | undefined
}

export async function openPicker(choice: Choice): Promise<void> {
  const id = `pick-${crypto.randomUUID()}`
  await api.storage.session.set({ [id]: choice })
  await api.windows.create({
    url: `picker.html#${id}`,
    type: 'popup',
    width: 760,
    height: 640,
  })
}

/** The window's own choice. It stays until the browser ends, so that a reload works. */
export async function currentChoice(): Promise<Choice | null> {
  const id = location.hash.slice(1)
  return ((await api.storage.session.get(id))[id] as Choice | undefined) ?? null
}
