import { expect, test } from 'vitest'
import { asDay, fill, starts, ticks } from './statistics'

/** Monday, 14 December 2026, which is 23 Azar 1405. */
const NOW = Date.UTC(2026, 11, 14)

test('days, weeks and months in both calendars', () => {
  const days = starts('day', NOW, 'en-US', 0)
  expect(days).toHaveLength(30)
  expect([days[0], days.at(-1)].map((d) => asDay(d!))).toEqual([
    [2026, 11, 15],
    [2026, 12, 14],
  ])
  const week = (first: number) => asDay(starts('week', NOW, 'en-US', first).at(-1)!)
  expect(week(0)).toEqual([2026, 12, 14])
  expect(week(5)).toEqual([2026, 12, 12])

  const english = starts('month', NOW, 'en-US', 0).map(asDay)
  expect(english).toHaveLength(12)
  expect([english[0], english[2], english[11]]).toEqual([
    [2026, 1, 1],
    [2026, 3, 1],
    [2026, 12, 1],
  ])
  // Azar starts on 22 November and Farvardin, the first month, on 21 March.
  const persian = starts('month', NOW, 'fa-IR', 5).map(asDay)
  expect([persian[3], persian[11]]).toEqual([
    [2026, 3, 21],
    [2026, 11, 22],
  ])
})

test('each day counts in its bar', () => {
  const day = (date: [number, number, number], bytes: number, peak: number) => ({
    date,
    bytes,
    peak,
    seconds: 10,
    saved: 5,
  })
  const weeks = starts('week', NOW, 'en-US', 0)
  const bars = fill(weeks, [
    day([2020, 1, 1], 1000, 1000),
    day([2026, 12, 7], 100, 30),
    day([2026, 12, 13], 50, 40),
    day([2026, 12, 14], 7, 7),
  ])
  expect(bars.at(-2)).toMatchObject({ bytes: 150, seconds: 20, peak: 40, saved: 10 })
  expect(bars.at(-1)).toMatchObject({ bytes: 7 })
  expect(bars.reduce((sum, b) => sum + b.bytes, 0)).toBe(157)
})

test('the lines of an axis are round and reach the top', () => {
  const GB = 1024 ** 3
  expect(ticks(0)).toEqual([0])
  expect(ticks(10 * GB)).toEqual([0, 5 * GB, 10 * GB])
  expect(ticks(3.2 * GB)).toEqual([0, 1, 2, 3, 4].map((n) => n * GB))
  for (const most of [1, 900, 1023, 1025, 5e6, 7.7e9, 3e12]) {
    const lines = ticks(most)
    expect(lines.at(-1)).toBeGreaterThanOrEqual(most)
    expect(lines.length).toBeLessThan(7)
  }
})
