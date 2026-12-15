// What the extension remembers. The browser ends the background script whenever it has
// nothing to do, so variables do not last.

import { api } from './browser'
import type { Language } from './languages'
import type { Reason, Status } from './messages'

export interface State {
  /** The latest news from the program. */
  status: Status | null
  /** The user has turned the extension off in this browser. */
  paused: boolean
  /** Why the program could not be reached the last time. */
  problem: Reason | null
  /** For the button on videos: pages cannot read our files with the texts. */
  labels: Labels | null
}

export interface Labels {
  language: Language
  download: string
  hide: string
}

const defaults: State = { status: null, paused: false, problem: null, labels: null }

export async function state(): Promise<State> {
  return (await api.storage.local.get({ ...defaults })) as unknown as State
}

export async function remember(change: Partial<State>): Promise<void> {
  await api.storage.local.set(change)
}

/** Calls `handler` with every change. */
export function onChange(handler: (change: Partial<State>) => void): void {
  api.storage.onChanged.addListener((changes, area) => {
    if (area !== 'local') return
    const entries = Object.entries(changes).map(([key, { newValue }]) => [key, newValue])
    handler(Object.fromEntries(entries) as Partial<State>)
  })
}
