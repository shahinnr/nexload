import { duration, size, t } from '../lib/i18n.svelte'
import type { Item } from '../lib/store.svelte'

export type Tone = 'accent' | 'good' | 'warn' | 'bad' | 'muted'

export function tone(item: Item): Tone {
  const { state, activity } = item.info
  if (state === 'completed') return 'good'
  if (state === 'failed') return 'bad'
  if (state !== 'active') return 'muted'
  return activity === 'offline' || activity === 'retrying' ? 'warn' : 'accent'
}

/** How much is here, such as "5 MB of 20 MB". */
export function amount(item: Item): string {
  if (item.info.state === 'completed') return size(item.downloaded)
  if (item.total === null) {
    return item.downloaded ? size(item.downloaded) : t('status.unknownSize')
  }
  return t('status.of', { done: size(item.downloaded), total: size(item.total) })
}

/** What is going on, in a few words. */
export function status(item: Item): string {
  const { state, activity } = item.info
  if (state === 'active') {
    if (activity) return t(`status.${activity}`)
    if (!item.speed) return t('status.connecting')
    return item.remaining === null ? '' : t('status.left', { time: duration(item.remaining) })
  }
  return t(`status.${state}`)
}
