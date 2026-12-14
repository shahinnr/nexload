import type { Segment } from './types'

export interface Cell {
  /** How much of this part of the file is here, from 0 to 1. */
  done: number
  /** A connection is writing here now. */
  active: boolean
}

/** Divides the file into equal cells, to draw it as a map. */
export function cells(segments: Segment[], total: number, count: number): Cell[] {
  const map = Array.from({ length: count }, () => ({ done: 0, active: false }))
  if (total <= 0) return map
  const width = total / count
  for (const [start, written, end, active] of segments) {
    const last = Math.min(count - 1, Math.floor(written / width))
    for (let i = Math.floor(start / width); i <= last; i++) {
      const from = Math.max(start, i * width)
      const to = Math.min(written, (i + 1) * width)
      if (to > from) map[i]!.done += (to - from) / width
    }
    if (active && written < end) map[last]!.active = true
  }
  return map
}
