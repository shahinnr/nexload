<!-- The browsers of this computer, and how to connect them. -->
<script lang="ts">
  import CircleCheck from '@lucide/svelte/icons/circle-check'
  import { api, events } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Browser } from '../lib/types'
  import Button from '../ui/Button.svelte'

  /** Names that no language translates. */
  const names = {
    chrome: 'Google Chrome',
    edge: 'Microsoft Edge',
    firefox: 'Mozilla Firefox',
    brave: 'Brave',
    opera: 'Opera',
    vivaldi: 'Vivaldi',
  }
  /** For loading the extension by hand. */
  const pages = {
    chrome: 'chrome://extensions',
    edge: 'edge://extensions',
    firefox: 'about:debugging#/runtime/this-firefox',
    brave: 'brave://extensions',
    opera: 'opera://extensions',
    vivaldi: 'vivaldi://extensions',
  }

  let browsers = $state.raw<Browser[]>([])
  function listen() {
    void store.run(async () => (browsers = await api.browsers()))
    const stop = events.browsers((now) => (browsers = now))
    return () => void stop.then((f) => f())
  }
</script>

{#snippet connected()}
  <span class="flex items-center gap-1.5 text-sm text-good">
    <CircleCheck size={15} aria-hidden />{t('settings.browser.connected')}
  </span>
{/snippet}

<div class="space-y-2.5" {@attach listen}>
  {#each browsers.filter(({ store }) => store) as { id, extension } (id)}
    <div class="flex min-h-12 items-center gap-2.5 rounded-xl border border-line px-3">
      <span class="flex-1">{names[id]}</span>
      {#if extension}
        {@render connected()}
      {:else}
        <Button
          aria-label="{t('settings.browser.connect')} {names[id]}"
          onclick={() => store.run(() => api.openStore(id))}
        >
          {t('settings.browser.connect')}
        </Button>
      {/if}
    </div>
  {/each}
  {#if browsers.some(({ store, extension }) => store && !extension)}
    <p class="text-sm text-muted">{t('settings.browser.connect.store')}</p>
  {/if}
  {#each browsers.filter(({ store }) => !store) as { id, extension } (id)}
    <details class="rounded-xl border border-line">
      <summary class="flex h-10 items-center gap-2.5 rounded-xl px-3 hover:bg-hover">
        <span class="flex-1">{names[id]}</span>
        {#if extension}
          {@render connected()}
        {:else}
          <span class="text-sm text-accent">{t('settings.browser.connect')}</span>
        {/if}
      </summary>
      <div class="space-y-3 px-3 pt-1 pb-3.5 text-sm">
        {#if extension}
          <p class="text-muted">{t('settings.browser.version', { version: extension })}</p>
        {/if}
        <ol class="list-decimal space-y-1.5 ps-5">
          <li>
            {t(`settings.browser.step.open${id === 'firefox' ? '.firefox' : ''}`)}
            <code dir="ltr" class="selectable rounded bg-hover px-1.5 py-0.5">{pages[id]}</code>
          </li>
          <li>{t(`settings.browser.step.load${id === 'firefox' ? '.firefox' : ''}`)}</li>
        </ol>
        <Button onclick={() => store.run(() => api.openExtension(id))}>
          {t('settings.browser.folder')}
        </Button>
      </div>
    </details>
  {/each}
  {#if !browsers.length}
    <p class="text-sm text-muted">{t('settings.browser.none')}</p>
  {/if}
</div>
