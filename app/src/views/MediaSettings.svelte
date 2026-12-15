<script lang="ts">
  import LoaderCircle from '@lucide/svelte/icons/loader-circle'
  import { api } from '../lib/api'
  import { Components } from '../lib/components.svelte'
  import { percent, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Component } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import Switch from '../ui/Switch.svelte'
  import FailureNote from './FailureNote.svelte'
  import InstallComponents from './InstallComponents.svelte'

  const components = new Components()
  let checking = $state(false)

  async function check() {
    checking = true
    const worked = await store.run(api.checkComponents)
    checking = false
    if (worked && !components.list.some((c) => c.update)) {
      store.toast({ kind: 'good', text: t('components.current') })
    }
  }

  function updating(id: Component['id']): string {
    const { busy, progress } = components
    if (busy !== id) return t('components.update')
    const share = progress?.total ? progress.downloaded / progress.total : 0
    return share === 1 ? t('components.unpacking') : percent(share)
  }
</script>

<div class="space-y-5" {@attach () => components.listen()}>
  <Switch
    label={t('settings.browser.videoButton')}
    hint={t('settings.browser.videoButton.hint')}
    checked={store.settings.browser.videoButton}
    onchange={(videoButton) =>
      store.saveSettings({ browser: { ...store.settings.browser, videoButton } })}
  />
  <section class="space-y-2.5">
    <h3 class="text-sm font-medium text-muted">{t('components.title')}</h3>
    <ul class="divide-y divide-line rounded-xl border border-line">
      {#each components.list as component (component.id)}
        <li class="flex min-h-14 items-center gap-3 px-3.5 py-2">
          <div class="min-w-0 flex-1">
            <p>
              <bdi class="font-medium">{component.name}</bdi>
              <span class="ms-1 text-sm text-muted">
                {#if component.version}<bdi class="selectable">{component.version.replace(/^v/, '')}</bdi>
                {:else}{t('components.none')}{/if}
              </span>
            </p>
            <p class="text-sm text-muted">{t(`components.${component.id}`)}</p>
          </div>
          {#if component.update}
            <Button
              kind="primary"
              disabled={components.busy !== null}
              title={component.update}
              onclick={() => components.install(component.id)}
            >
              {updating(component.id)}
            </Button>
          {/if}
        </li>
      {/each}
    </ul>
    {#if components.missing}
      <InstallComponents {components} />
    {:else}
      {#if components.failure}<FailureNote failure={components.failure} />{/if}
      <Button disabled={checking || components.busy !== null} onclick={check}>
        {#if checking}<LoaderCircle size={15} class="animate-spin" aria-hidden />{/if}
        {t('components.check')}
      </Button>
    {/if}
  </section>
</div>
