import { date, duration, size, t } from '../lib/i18n.svelte'
import { store, type Item } from '../lib/store.svelte'

export type Tone = 'accent' | 'good' | 'warn' | 'bad' | 'muted'

export function tone(item: Item): Tone {
  const { state, activity, outcome } = item.info
  if (state === 'completed') return outcome.problem ? 'warn' : activity ? 'accent' : 'good'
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
  const key = item.info.planned ? 'status.ofAbout' : 'status.of'
  return t(key, { done: size(item.downloaded), total: size(item.total) })
}

/** What is going on, in a few words. */
export function status(item: Item): string {
  const { state, activity, outcome, completedAt } = item.info
  if (activity) return t(`status.${activity}`)
  if (state === 'active') {
    if (!item.speed) return t('status.connecting')
    return item.remaining === null ? '' : t('status.left', { time: duration(item.remaining) })
  }
  if (state === 'waiting') {
    const running = store.queues.some((queue) => queue.id === item.info.queue && queue.running)
    return t(running ? 'status.waiting' : 'status.held')
  }
  if (state === 'completed') {
    const what = t(outcome.extracted ? 'status.extracted' : 'status.completed')
    return completedAt ? `${what} · ${date(completedAt * 1000)}` : what
  }
  return t(`status.${state}`)
}

/** What went wrong, with the download or with what was to happen after it. */
export function problem(item: Item): string | null {
  const failure = item.info.error ?? item.info.outcome.problem
  return failure && store.explain(failure)
}
