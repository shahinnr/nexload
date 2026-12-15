<!-- The introduction at the first start. Everything in it is also in the settings. -->
<script lang="ts">
  import { api } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Button from '../ui/Button.svelte'
  import Dialog from '../ui/Dialog.svelte'
  import Field from '../ui/Field.svelte'
  import AutostartSwitch from './AutostartSwitch.svelte'
  import BrowserList from './BrowserList.svelte'
  import FolderField from './FolderField.svelte'
  import LanguageSelect from './LanguageSelect.svelte'
  import LookSettings from './LookSettings.svelte'

  const steps = ['look', 'folder', 'browser'] as const
  let at = $state(0)
  const step = $derived(steps[at]!)
  const last = $derived(at === steps.length - 1)

  /** However it is closed, it does not come back. */
  const finish = () => void store.saveSettings({ welcomed: true })

  const save = (downloadFolder: string) => store.saveSettings({ downloadFolder })

  function next() {
    if (last) finish()
    else at += 1
  }
</script>

<Dialog
  title={t('welcome.title', { app: store.app.appName })}
  onclose={finish}
  onsubmit={next}
  size="w-[38rem]"
>
  <div class="h-[min(31rem,100vh-13rem)] space-y-5">
    <div>
      <p class="text-sm text-muted">
        {t('welcome.step', { step: at + 1, steps: steps.length })}
      </p>
      <h3 class="text-xl font-semibold" aria-live="polite">{t(`welcome.${step}`)}</h3>
      <p class="text-muted">{t(`welcome.${step}.hint`)}</p>
    </div>
    {#if step === 'look'}
      <Field label={t('settings.language')} inline>
        {#snippet children(id)}<LanguageSelect {id} />{/snippet}
      </Field>
      <LookSettings brief />
    {:else if step === 'folder'}
      <Field label={t('settings.folder')}>
        {#snippet children(id)}
          <FolderField
            {id}
            value={store.settings.downloadFolder}
            onchange={save}
            onbrowse={async () => {
              const folder = await api.pickFolder(store.settings.downloadFolder)
              if (folder) await save(folder)
            }}
          />
        {/snippet}
      </Field>
      <AutostartSwitch />
    {:else}
      <BrowserList />
    {/if}
  </div>

  {#snippet footer()}
    <span class="flex-1">
      {#if !last}
        <Button kind="quiet" onclick={finish}>{t('welcome.skip')}</Button>
      {/if}
    </span>
    {#if at > 0}<Button onclick={() => (at -= 1)}>{t('welcome.back')}</Button>{/if}
    <Button kind="primary" type="submit">{t(last ? 'welcome.finish' : 'welcome.next')}</Button>
  {/snippet}
</Dialog>
