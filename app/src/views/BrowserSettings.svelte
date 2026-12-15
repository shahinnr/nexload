<script lang="ts">
  import { parseSites, parseTypes } from '../lib/files'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { BrowserSettings } from '../lib/types'
  import Field from '../ui/Field.svelte'
  import Select from '../ui/Select.svelte'
  import Switch from '../ui/Switch.svelte'
  import BrowserList from './BrowserList.svelte'

  const MB = 1 << 20

  const settings = $derived(store.settings.browser)
  const save = (change: Partial<BrowserSettings>) =>
    store.saveSettings({ browser: { ...settings, ...change } })
</script>

<section class="space-y-2.5">
  <h3 class="text-sm font-medium text-muted">{t('settings.browser.list')}</h3>
  <BrowserList />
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
