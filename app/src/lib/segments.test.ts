import { expect, test } from 'vitest'
import { cells } from './segments'

test('an empty file has only empty cells', () => {
  expect(cells([[0, 0, 100, false]], 100, 4).every((c) => c.done === 0 && !c.active)).toBe(true)
})

test('cells show how much of their own part is there', () => {
  const map = cells([[0, 50, 100, false]], 100, 4)
  expect(map.map((c) => c.done)).toEqual([1, 1, 0, 0])
})

test('a segment that ends inside of a cell fills it partly', () => {
  const [cell] = cells([[0, 5, 100, false]], 100, 4)
  expect(cell!.done).toBeCloseTo(0.2)
})

test('several segments add up in one cell', () => {
  const [cell] = cells(
    [
      [0, 10, 25, false],
      [25, 35, 50, false],
      [50, 50, 100, false],
    ],
    100,
    1,
  )
  expect(cell!.done).toBeCloseTo(0.2)
})

test('the cell where a connection writes is marked', () => {
  const map = cells([[0, 30, 100, true]], 100, 4)
  expect(map.map((c) => c.active)).toEqual([false, true, false, false])
})

test('an unknown size gives no division by zero', () => {
  expect(cells([], 0, 3).map((c) => c.done)).toEqual([0, 0, 0])
})
