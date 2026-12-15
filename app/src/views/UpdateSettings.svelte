<!-- New versions of the program itself. -->
<script lang="ts">
  import { api, asFailure } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Failure } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Switch from '../ui/Switch.svelte'
  import FailureNote from './FailureNote.svelte'

  let busy = $state<'check' | 'install' | null>(null)
  let checked = $state(false)
  let failure = $state.raw<Failure | null>(null)
  const version = $derived(store.update.version)

  async function attempt(what: 'check' | 'install', action: () => Promise<void>) {
    busy = what
    failure = null
    try {
      await action()
    } catch (error) {
      failure = asFailure(error)
    } finally {
      busy = null
    }
  }

  const check = () =>
    attempt('check', async () => {
      store.update = await api.checkUpdate()
      checked = true
    })
  // The program ends when this has worked.
  const install = () => attempt('install', api.installUpdate)
</script>

{#if store.update.supported}
  <Switch
    label={t('update.auto')}
    checked={store.settings.checkUpdates}
    onchange={(checkUpdates) => store.saveSettings({ checkUpdates })}
  />
  <div class="space-y-3" role="status">
    {#if version}
      <div>
        <p class="font-medium">{t('update.available', { version })}</p>
        <p class="text-sm text-muted">
          {t(busy === 'install' ? 'update.installing' : 'update.install.hint')}
        </p>
      </div>
      <Button kind="primary" disabled={busy !== null} onclick={install}>
        {t('update.install')}
      </Button>
    {:else}
      <div class="flex items-center gap-3">
        <Button disabled={busy !== null} onclick={check}>{t('update.check')}</Button>
        {#if checked && !busy && !failure}
          <span class="text-sm text-muted">{t('update.current')}</span>
        {/if}
      </div>
    {/if}
  </div>
  {#if failure}<FailureNote {failure} />{/if}
{:else}
  <p class="text-sm text-muted">{t('update.none')}</p>
{/if}
