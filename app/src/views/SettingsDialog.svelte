<script lang="ts">
  import Cable from '@lucide/svelte/icons/cable'
  import CalendarClock from '@lucide/svelte/icons/calendar-clock'
  import FolderCog from '@lucide/svelte/icons/folder-cog'
  import Gauge from '@lucide/svelte/icons/gauge'
  import Clapperboard from '@lucide/svelte/icons/clapperboard'
  import Globe from '@lucide/svelte/icons/globe'
  import MousePointerClick from '@lucide/svelte/icons/mouse-pointer-click'
  import Palette from '@lucide/svelte/icons/palette'
  import SlidersHorizontal from '@lucide/svelte/icons/sliders-horizontal'
  import Wrench from '@lucide/svelte/icons/wrench'
  import { api } from '../lib/api'
  import { number, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Settings } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'
  import Field from '../ui/Field.svelte'
  import Select from '../ui/Select.svelte'
  import SpeedField from '../ui/SpeedField.svelte'
  import Switch from '../ui/Switch.svelte'
  import BrowserSettings from './BrowserSettings.svelte'
  import FileSettings from './FileSettings.svelte'
  import FolderField from './FolderField.svelte'
  import HotkeyField from './HotkeyField.svelte'
  import MediaSettings from './MediaSettings.svelte'
  import NetworkSettings from './NetworkSettings.svelte'
  import QueueSettings from './QueueSettings.svelte'

  let { page: first, onclose }: { page: string; onclose: () => void } = $props()

  const pages = [
    ['general', SlidersHorizontal],
    ['appearance', Palette],
    ['queues', CalendarClock],
    ['files', FolderCog],
    ['browser', MousePointerClick],
    ['media', Clapperboard],
    ['connections', Cable],
    ['network', Globe],
    ['speed', Gauge],
    ['advanced', Wrench],
  ] as const
  type Page = (typeof pages)[number][0]
  // svelte-ignore state_referenced_locally
  let page = $state(first as Page)

  const settings = $derived(store.settings)
  // Everything is saved at once; there is no button to forget.
  const save = (change: Partial<Settings>) => store.saveSettings(change)
  const counts = (from: number[]) => from.map((n) => [String(n), number(n)] as [string, string])

  function onkeydown(event: KeyboardEvent) {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key]
    if (!step) return
    event.preventDefault()
    const at = pages.findIndex(([name]) => name === page)
    page = pages[(at + step + pages.length) % pages.length]![0]
    document.getElementById(`settings-${page}`)?.focus()
  }
</script>

<Dialog title={t('settings.title')} {onclose} size="w-[50rem]">
  <div class="flex h-[27rem] gap-6">
    <div
      role="tablist"
      tabindex="-1"
      aria-orientation="vertical"
      aria-label={t('settings.title')}
      class="w-44 shrink-0 space-y-0.5"
      {onkeydown}
    >
      {#each pages as [name, Icon] (name)}
        <button
          id="settings-{name}"
          type="button"
          role="tab"
          aria-selected={page === name}
          aria-controls="settings-page"
          tabindex={page === name ? 0 : -1}
          class="flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-start transition-colors {page ===
          name
            ? 'bg-press font-medium'
            : 'text-muted hover:bg-hover hover:text-text'}"
          onclick={() => (page = name)}
        >
          <Icon size={16} aria-hidden />{t(`settings.${name}`)}
        </button>
      {/each}
    </div>

    <!-- A new element for each page starts at its top. -->
    {#key page}
      <div
        id="settings-page"
        role="tabpanel"
        aria-labelledby="settings-{page}"
        class="-me-5 min-w-0 flex-1 space-y-5 overflow-y-auto pe-5 pb-3"
      >
        {#if page === 'general'}
          <Field label={t('settings.folder')}>
            {#snippet children(id)}
              <FolderField
                {id}
                value={settings.downloadFolder}
                onchange={(downloadFolder) => save({ downloadFolder })}
                onbrowse={async () => {
                  const folder = await api.pickFolder(settings.downloadFolder)
                  if (folder) await save({ downloadFolder: folder })
                }}
              />
            {/snippet}
          </Field>
          <Field label={t('settings.hotkey')} hint={t('settings.hotkey.hint')} inline>
            {#snippet children(id)}
              <HotkeyField
                {id}
                value={settings.quickAddHotkey}
                onchange={(quickAddHotkey) => save({ quickAddHotkey })}
              />
            {/snippet}
          </Field>
          <Switch
            label={t('settings.watchClipboard')}
            hint={t('settings.watchClipboard.hint')}
            checked={settings.watchClipboard}
            onchange={(watchClipboard) => save({ watchClipboard })}
          />
          <Switch
            label={t('settings.closeToTray')}
            hint={t('settings.closeToTray.hint')}
            checked={settings.closeToTray}
            onchange={(closeToTray) => save({ closeToTray })}
          />
          <Switch
            label={t('settings.resumeOnStart')}
            checked={settings.resumeOnStart}
            onchange={(resumeOnStart) => save({ resumeOnStart })}
          />
          <Switch
            label={t('settings.notifyCompleted')}
            checked={settings.notifyCompleted}
            onchange={(notifyCompleted) => save({ notifyCompleted })}
          />
          <Switch
            label={t('settings.notifyFailed')}
            checked={settings.notifyFailed}
            onchange={(notifyFailed) => save({ notifyFailed })}
          />
        {:else if page === 'appearance'}
          <Field label={t('settings.theme')} inline>
            {#snippet children(id)}
              <Select
                {id}
                class="w-48"
                value={settings.theme}
                options={[
                  ['system', t('settings.theme.system')],
                  ['light', t('settings.theme.light')],
                  ['dark', t('settings.theme.dark')],
                ]}
                onchange={(theme) => save({ theme })}
              />
            {/snippet}
          </Field>
          <Field label={t('settings.language')} inline>
            {#snippet children(id)}
              <!-- Each language is written in itself, to be found by whoever needs it. -->
              <Select
                {id}
                class="w-48"
                value={settings.language}
                options={[
                  ['system', t('settings.language.system')],
                  ['en', 'English'],
                  ['fa', 'فارسی'],
                ]}
                onchange={(language) => save({ language })}
              />
            {/snippet}
          </Field>
        {:else if page === 'queues'}
          <QueueSettings />
        {:else if page === 'files'}
          <FileSettings />
        {:else if page === 'browser'}
          <BrowserSettings />
        {:else if page === 'media'}
          <MediaSettings />
        {:else if page === 'connections'}
          <Switch
            label={t('settings.automatic')}
            hint={t('settings.automatic.hint')}
            checked={settings.connections === null}
            onchange={(automatic) => save({ connections: automatic ? null : 8 })}
          />
          {#if settings.connections !== null}
            <Field label={t('settings.fixed')} hint={t('settings.newOnly')} inline>
              {#snippet children(id)}
                <Select
                  {id}
                  class="w-28"
                  value={String(settings.connections)}
                  options={counts([1, 2, 4, 6, 8, 12, 16, 24, 32])}
                  onchange={(n) => save({ connections: Number(n) })}
                />
              {/snippet}
            </Field>
          {/if}
          <Field label={t('settings.maxPerHost')} inline>
            {#snippet children(id)}
              <Select
                {id}
                class="w-28"
                value={String(settings.maxPerHost)}
                options={counts([1, 2, 4, 8, 16, 24, 32])}
                onchange={(n) => save({ maxPerHost: Number(n) })}
              />
            {/snippet}
          </Field>
          <Field label={t('settings.maxTotal')} inline>
            {#snippet children(id)}
              <Select
                {id}
                class="w-28"
                value={String(settings.maxTotal)}
                options={counts([8, 16, 32, 64, 128])}
                onchange={(n) => save({ maxTotal: Number(n) })}
              />
            {/snippet}
          </Field>
        {:else if page === 'network'}
          <NetworkSettings />
        {:else if page === 'speed'}
          <Switch
            label={t('settings.limitSpeed')}
            checked={settings.limitSpeed}
            onchange={(limitSpeed) => save({ limitSpeed })}
          />
          {#if settings.limitSpeed}
            <Field label={t('detail.limit')} inline>
              {#snippet children(id)}
                <SpeedField
                  {id}
                  value={settings.speedLimit}
                  onchange={(speedLimit) => save({ speedLimit })}
                />
              {/snippet}
            </Field>
          {/if}
          <Switch
            label={t('settings.smartMode')}
            hint={t('settings.smartMode.hint')}
            checked={settings.smartMode}
            onchange={(smartMode) => save({ smartMode })}
          />
        {:else}
          <div>
            <p class="font-medium">
              {store.app.appName}
              <span class="font-normal text-muted">
                {t('settings.version', { version: store.app.version })}
              </span>
            </p>
            <p class="text-sm text-muted">{t('settings.privacy')}</p>
          </div>
          <Button onclick={() => store.run(api.openLogs)}>{t('action.logs')}</Button>
        {/if}
      </div>
    {/key}
  </div>
</Dialog>
