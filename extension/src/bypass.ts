// The key that leaves a download to the browser. The page tells us when a link is clicked
// while it is held, and the next download is let through.

import { api } from './browser'

/** Servers may take a while to answer. */
const patience = 15_000
const name = 'bypass'

export async function setBypass(): Promise<void> {
  await api.storage.session.set({ [name]: Date.now() + patience })
}

/** Whether to let this download through. Counts for one only. */
export async function takeBypass(): Promise<boolean> {
  const until = (await api.storage.session.get(name))[name]
  await api.storage.session.remove(name)
  return typeof until === 'number' && Date.now() < until
}
