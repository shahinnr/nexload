import { readFileSync } from 'node:fs'
import { expect, test } from 'vitest'
import { colorsOf, density, fromHex, presetNames, toLinear, within } from './theme'

type Color = [number, number, number]

const css = readFileSync('src/app.css', 'utf8')

/** The lightness of a role in `app.css`, first for the light theme and then for the dark. */
function lightness(role: string): [number, number] {
  const found = [...css.matchAll(new RegExp(`--${role}: oklch\\((?:calc\\()?([\\d.]+)`, 'g'))]
  return [Number(found[0]![1]), Number(found[1]![1])]
}

const luminance = (color: Color) => {
  const [r, g, b] = toLinear(...color).map((v) => Math.min(1, Math.max(0, v))) as Color
  return 0.2126 * r + 0.7152 * g + 0.0722 * b
}

function contrast(one: Color, other: Color) {
  const [a, b] = [luminance(one), luminance(other)]
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
}

const strong = ['#ffd400', '#00ff66', '#0000ff', '#ff00ff', '#00ffff', '#ff0000', '#000000', '#ffffff']
const colors = [...presetNames, ...strong]

test('texts are readable with every colour', () => {
  const white: Color = [1, 0, 0]
  for (const color of colors) {
    const { hue, deep, bright } = colorsOf(color)
    const role = (name: string, theme: 0 | 1, chroma: number): Color => [
      lightness(name)[theme],
      chroma,
      hue,
    ]
    const check = (what: string, one: Color, other: Color) =>
      expect(contrast(one, other), `${color}: ${what}`).toBeGreaterThanOrEqual(4.5)
    for (const theme of [0, 1] as const) {
      check(`fill ${theme}`, white, role('accent-fill', theme, deep))
      check(`hover ${theme}`, white, role('accent-hover', theme, deep))
      for (const back of ['window', 'paper']) {
        const tinted = role(back, theme, theme ? 0.03 : 0.015)
        check(`accent on ${back} ${theme}`, role('accent', theme, theme ? bright : deep), tinted)
        check(`muted on ${back} ${theme}`, role('muted', theme, 0.015), tinted)
      }
    }
  }
})

test('texts are readable on the clearest glass', () => {
  // What Windows makes of a white window behind a dark one and of a black one behind a light
  // one, measured on a photograph of the screen.
  const behind = [135, 146].map((value) => value / 255)
  const toScreen = (v: number) => (v <= 0.0031308 ? 12.92 * v : 1.055 * v ** (1 / 2.4) - 0.055)
  const toLight = (v: number) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4)
  for (const theme of [0, 1] as const) {
    const own = toScreen(luminance([lightness('window')[theme], 0, 0]))
    const part = density(100) / 100
    const glass = toLight(own * part + behind[theme]! * (1 - part))
    // The third and the fourth are those for glass.
    const muted = [...css.matchAll(/--muted: oklch\(([\d.]+)/g)].map((found) => Number(found[1]))
    const text = luminance([muted[2 + theme]!, 0, 0])
    const ratio = (Math.max(text, glass) + 0.05) / (Math.min(text, glass) + 0.05)
    expect(ratio, `theme ${theme}`).toBeGreaterThanOrEqual(4.5)
  }
})

test('colours come from the usual notation', () => {
  const [hue, chroma] = fromHex('#ff0000')
  expect(hue).toBeCloseTo(29.2, 0)
  expect(chroma).toBeCloseTo(0.258, 2)
  expect(fromHex('#808080')[1]).toBeLessThan(0.001)
})

test('no more colour than a screen can show', () => {
  expect(within(0.54, 0.02, 100)).toBe(0.02)
  const most = within(0.54, 0.3, 195)
  expect(most).toBeGreaterThan(0.05)
  expect(Math.min(...toLinear(0.54, most, 195))).toBeGreaterThan(-0.01)
})
