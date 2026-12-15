// The button in the browser's toolbar.

import { api } from './browser'
import { state } from './state'

export async function refreshIcon(): Promise<void> {
  const { paused } = await state()
  const suffix = paused ? '-off' : ''
  const path = { 16: `icons/16${suffix}.png`, 32: `icons/32${suffix}.png` }
  await api.action.setIcon({ path })
}

async function badge(text: string, color: string, milliseconds: number) {
  await api.action.setBadgeBackgroundColor({ color })
  await api.action.setBadgeText({ text })
  setTimeout(() => void api.action.setBadgeText({ text: '' }), milliseconds)
}

/** The program has a download. */
export const flash = () => badge('✓', '#4f46e5', 2500)

/** Something that the user asked for did not work. The popup says why. */
export async function alarm(): Promise<void> {
  await badge('!', '#c0392b', 10_000)
  try {
    await api.action.openPopup()
  } catch {
    // Not every browser allows this, and the button still shows the mark.
  }
}
