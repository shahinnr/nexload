/**
 * The name of a key combination for the system, or `null` while only modifiers are down.
 * Uses the position of the key, so that it works with a Persian keyboard layout too.
 */
export function combination(event: KeyboardEvent): string | null {
  const key = event.code.replace(/^(Key|Digit)/, '')
  if (!/^([A-Z0-9]|F\d{1,2})$/.test(key)) return null
  const modifiers = [
    event.ctrlKey && 'Ctrl',
    event.altKey && 'Alt',
    event.shiftKey && 'Shift',
    event.metaKey && 'Super',
  ].filter(Boolean)
  // Without a modifier the key could not be used for typing any more.
  const enough = modifiers.some((m) => m !== 'Shift') || key.length > 1
  return enough ? [...modifiers, key].join('+') : null
}
