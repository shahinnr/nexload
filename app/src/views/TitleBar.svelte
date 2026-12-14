<script lang="ts">
  import Copy from '@lucide/svelte/icons/copy'
  import Minus from '@lucide/svelte/icons/minus'
  import Square from '@lucide/svelte/icons/square'
  import X from '@lucide/svelte/icons/x'
  import { getCurrentWindow } from '@tauri-apps/api/window'
  import { api, events, inApp } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Logo from './Logo.svelte'

  const appWindow = inApp ? getCurrentWindow() : null
  let maximized = $state(false)
  let pointer = $state<'over' | 'down' | 'away'>('away')

  /** An invisible window lies over this button, so that Windows offers snap layouts. */
  function coverMaximize(button: HTMLElement) {
    const place = () => {
      const r = button.getBoundingClientRect()
      const { top, width, height } = r
      api
        .placeMaximizeButton({ right: innerWidth - r.right, top, width, height })
        .catch(console.error)
      appWindow?.isMaximized().then((yes) => (maximized = yes), console.error)
    }
    place()
    addEventListener('resize', place)
    const stop = events.maximizeButton((now) => (pointer = now))
    return () => {
      removeEventListener('resize', place)
      void stop.then((f) => f())
    }
  }

  const button = 'flex h-full w-[46px] items-center justify-center transition-colors'
</script>

<!-- The window buttons stay on the right in every language, as everywhere in Windows. -->
<header dir="ltr" data-tauri-drag-region class="flex h-10 shrink-0 items-center">
  <div data-tauri-drag-region class="pointer-events-none flex items-center gap-2.5 ps-4">
    <Logo />
    <span class="text-sm font-semibold">{store.app.appName}</span>
  </div>
  <div data-tauri-drag-region class="h-full flex-1"></div>
  <button
    type="button"
    tabindex="-1"
    aria-label={t('window.minimize')}
    class="{button} hover:bg-hover active:bg-press"
    onclick={() => appWindow?.minimize()}><Minus size={15} strokeWidth={1.6} /></button
  >
  <button
    {@attach coverMaximize}
    type="button"
    tabindex="-1"
    aria-label={t(maximized ? 'window.restore' : 'window.maximize')}
    class="{button} {{ over: 'bg-hover', down: 'bg-press', away: '' }[pointer]}"
    onclick={() => appWindow?.toggleMaximize()}
  >
    {#if maximized}
      <Copy size={13} strokeWidth={1.6} class="-scale-x-100" />
    {:else}
      <Square size={12} strokeWidth={1.6} />
    {/if}
  </button>
  <button
    type="button"
    tabindex="-1"
    aria-label={t('window.close')}
    class="{button} hover:bg-[#c42b1c] hover:text-white"
    onclick={() => appWindow?.close()}><X size={16} strokeWidth={1.6} /></button
  >
</header>
