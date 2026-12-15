<script lang="ts">
  import CircleCheck from '@lucide/svelte/icons/circle-check'
  import { api, events } from '../lib/api'
  import { parseSites, parseTypes } from '../lib/files'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Browser, BrowserSettings } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Field from '../ui/Field.svelte'
  import Select from '../ui/Select.svelte'
  import Switch from '../ui/Switch.svelte'

  const MB = 1 << 20
  /** Names that no language translates. */
  const names = { chrome: 'Google Chrome', edge: 'Microsoft Edge', firefox: 'Mozilla Firefox' }
  const pages = {
    chrome: 'chrome://extensions',
    edge: 'edge://extensions',
    firefox: 'about:debugging#/runtime/this-firefox',
  }

  const settings = $derived(store.settings.browser)
  const save = (change: Partial<BrowserSettings>) =>
    store.saveSettings({ browser: { ...settings, ...change } })

  let browsers = $state.raw<Browser[]>([])
  function listen() {
    void store.run(async () => (browsers = await api.browsers()))
    const stop = events.browsers((now) => (browsers = now))
    return () => void stop.then((f) => f())
  }
</script>

<section class="space-y-2.5" {@attach listen}>
  <h3 class="text-sm font-medium text-muted">{t('settings.browser.list')}</h3>
  {#each browsers as { id, extension } (id)}
    <details class="rounded-xl border border-line">
      <summary class="flex h-10 items-center gap-2.5 rounded-xl px-3 hover:bg-hover">
        <span class="flex-1">{names[id]}</span>
        {#if extension}
          <span class="flex items-center gap-1.5 text-sm text-good">
            <CircleCheck size={15} aria-hidden />{t('settings.browser.connected')}
          </span>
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
  {:else}
    <p class="text-sm text-muted">{t('settings.browser.none')}</p>
  {/each}
</section>

<Switch
  label={t('settings.browser.capture')}
  hint={t('settings.browser.capture.hint')}
  checked={settings.capture}
  onchange={(capture) => save({ capture })}
/>
<Switch
  label={t('settings.browser.ask')}
  hint={t('settings.browser.ask.hint')}
  checked={settings.ask}
  onchange={(ask) => save({ ask })}
/>
<Field label={t('settings.browser.files')} inline>
  {#snippet children(id)}
    <Select
      {id}
      class="w-52"
      value={settings.files}
      options={[
        ['categories', t('settings.browser.files.categories')],
        ['all', t('settings.browser.files.all')],
        ['types', t('settings.browser.files.types')],
      ]}
      onchange={(files) => save({ files })}
    />
  {/snippet}
</Field>
{#if settings.files === 'types'}
  <Field label={t('settings.category.types')} hint={t('settings.category.types.hint')}>
    {#snippet children(id)}
      <input
        {id}
        dir="ltr"
        class="field"
        spellcheck="false"
        value={settings.types.join(' ')}
        onchange={(e) => save({ types: parseTypes(e.currentTarget.value) })}
      />
    {/snippet}
  </Field>
{/if}
<Field label={t('settings.browser.minSize')} hint={t('settings.browser.minSize.hint')} inline>
  {#snippet children(id)}
    <span class="flex shrink-0 items-center gap-2">
      <input
        {id}
        dir="ltr"
        type="number"
        min="0"
        step="0.1"
        class="field w-24!"
        value={+(settings.minSize / MB).toFixed(2)}
        onchange={(e) => {
          const minSize = Math.round(Number(e.currentTarget.value) * MB)
          e.currentTarget.setAttribute('aria-invalid', String(minSize < 0))
          if (minSize >= 0) void save({ minSize })
        }}
      />
      <span class="text-sm text-muted">{t('unit.megabytes')}</span>
    </span>
  {/snippet}
</Field>
<Field label={t('settings.browser.excluded')} hint={t('settings.browser.excluded.hint')}>
  {#snippet children(id)}
    <textarea
      {id}
      dir="ltr"
      class="field"
      rows="3"
      spellcheck="false"
      placeholder="example.com"
      value={settings.excluded.join('\n')}
      onchange={(e) => {
        const excluded = parseSites(e.currentTarget.value)
        e.currentTarget.value = excluded.join('\n')
        void save({ excluded })
      }}></textarea>
  {/snippet}
</Field>
<Field label={t('settings.browser.bypass')} hint={t('settings.browser.bypass.hint')} inline>
  {#snippet children(id)}
    <Select
      {id}
      class="w-32"
      value={settings.bypassKey}
      options={[
        ['alt', 'Alt'],
        ['ctrl', 'Ctrl'],
        ['shift', 'Shift'],
        ['none', t('settings.hotkey.none')],
      ]}
      onchange={(bypassKey) => save({ bypassKey })}
    />
  {/snippet}
</Field>
