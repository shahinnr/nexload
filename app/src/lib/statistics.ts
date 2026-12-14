// Puts the days that the program has counted into the bars of a chart.

import type { Day, DayStatistics } from './types'

export type Span = 'day' | 'week' | 'month'

/** Bars of each kind. */
export const COUNT: Record<Span, number> = { day: 30, week: 12, month: 12 }

export interface Bucket {
  /** The first day, as midnight in UTC. All dates here are, to be free of time zones. */
  start: number
  bytes: number
  seconds: number
  peak: number
  saved: number
}

const DAY = 86_400_000

export function today(now = new Date()): number {
  return Date.UTC(now.getFullYear(), now.getMonth(), now.getDate())
}

export function asDay(time: number): Day {
  const date = new Date(time)
  return [date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate()]
}

/** Days since the start of the month in the calendar of the language. */
function dayOfMonth(time: number, locale: string): number {
  const format = new Intl.DateTimeFormat(`${locale}-u-nu-latn`, { day: 'numeric', timeZone: 'UTC' })
  return Number(format.formatToParts(time).find((part) => part.type === 'day')!.value) - 1
}

/** The first days of all bars, oldest first. `firstWeekday` is 0 for Monday. */
export function starts(span: Span, now: number, locale: string, firstWeekday: number): number[] {
  const weekday = (new Date(now).getUTCDay() + 6) % 7
  let start = now
  if (span === 'week') start -= ((weekday - firstWeekday + 7) % 7) * DAY
  if (span === 'month') start -= dayOfMonth(now, locale) * DAY
  const found = [start]
  while (found.length < COUNT[span]) {
    if (span === 'month') {
      // The last day of the month before tells how long that was.
      start -= DAY
      start -= dayOfMonth(start, locale) * DAY
    } else {
      start -= (span === 'week' ? 7 : 1) * DAY
    }
    found.unshift(start)
  }
  return found
}

export function fill(starts: number[], days: DayStatistics[]): Bucket[] {
  const buckets = starts.map((start) => ({ start, bytes: 0, seconds: 0, peak: 0, saved: 0 }))
  for (const day of days) {
    const [year, month, date] = day.date
    const time = Date.UTC(year, month - 1, date)
    const bucket = buckets.findLast((b) => b.start <= time)
    if (!bucket) continue
    bucket.bytes += day.bytes
    bucket.seconds += day.seconds
    bucket.peak = Math.max(bucket.peak, day.peak)
    bucket.saved += day.saved
  }
  return buckets
}

/** Round sizes for the lines of an axis, from 0 up to at least `most`. */
export function ticks(most: number): number[] {
  if (most <= 0) return [0]
  const unit = 1024 ** Math.floor(Math.log(Math.max(most, 1)) / Math.log(1024))
  const rough = most / unit / 4
  const power = 10 ** Math.floor(Math.log10(rough))
  const factor = [1, 2, 5, 10].find((f) => f * power >= rough)!
  const step = factor * power * unit
  return Array.from({ length: Math.ceil(most / step - 1e-9) + 1 }, (_, i) => i * step)
}
