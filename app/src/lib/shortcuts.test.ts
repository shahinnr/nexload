import { expect, test } from 'vitest'
import { combination } from './shortcuts'

const press = (code: string, ...keys: string[]) =>
  combination({
    code,
    ctrlKey: keys.includes('ctrl'),
    altKey: keys.includes('alt'),
    shiftKey: keys.includes('shift'),
    metaKey: false,
  } as KeyboardEvent)

test('names of shortcuts', () => {
  expect(press('KeyD', 'ctrl', 'shift')).toBe('Ctrl+Shift+D')
  expect(press('Digit5', 'alt')).toBe('Alt+5')
  expect(press('F9')).toBe('F9')
})

test('keys for typing need a modifier', () => {
  expect(press('KeyD')).toBeNull()
  expect(press('KeyD', 'shift')).toBeNull()
  expect(press('ControlLeft', 'ctrl')).toBeNull()
})
