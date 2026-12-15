import './app.css'
import { mount } from 'svelte'
import App from './App.svelte'
import MediaPicker from './MediaPicker.svelte'
import QuickAdd from './QuickAdd.svelte'
import { asFailure, inApp, label } from './lib/api'
import { store } from './lib/store.svelte'
import { applyTheme } from './lib/theme'

const target = document.getElementById('app')!
const dark = matchMedia('(prefers-color-scheme: dark)')

// "Transparency effects" and "Contrast themes" in the settings of Windows.
const opaque = matchMedia('(prefers-reduced-transparency: reduce), (forced-colors: active)')

const dress = () =>
  applyTheme(store.settings, {
    backdrops: store.app.backdrops && !opaque.matches,
    dark: dark.matches,
  })

// A web page's menu and shortcuts have no place in a program. Text fields keep theirs.
addEventListener('contextmenu', (event) => {
  if (!(event.target as Element).closest('input, textarea, .selectable')) event.preventDefault()
})
addEventListener('keydown', (event) => {
  const reload = event.key === 'F5' || (event.ctrlKey && event.code === 'KeyR')
  const browser = event.ctrlKey && ['KeyP', 'KeyG', 'KeyJ', 'KeyU', 'KeyS'].includes(event.code)
  if (inApp && import.meta.env.PROD && (reload || browser)) event.preventDefault()
})

try {
  await store.start()
  document.title = store.app.appName
  for (const query of [dark, opaque]) query.addEventListener('change', dress)
  $effect.root(() => {
    $effect(dress)
  })
  mount({ quick: QuickAdd, media: MediaPicker }[label] ?? App, { target })
} catch (error) {
  // Without a snapshot there is not even a language, so this is the one untranslated text.
  console.error(error)
  target.textContent = `The program did not answer: ${asFailure(error).message}`
}
