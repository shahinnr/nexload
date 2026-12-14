<script lang="ts">
  import PauseAll from '@lucide/svelte/icons/pause'
  import StartAll from '@lucide/svelte/icons/play'
  import Plus from '@lucide/svelte/icons/plus'
  import Search from '@lucide/svelte/icons/search'
  import X from '@lucide/svelte/icons/x'
  import { api } from './lib/api'
  import { has, plural, t } from './lib/i18n.svelte'
  import { store } from './lib/store.svelte'
  import Button from './ui/Button.svelte'
  import IconButton from './ui/IconButton.svelte'
  import AddDialog from './views/AddDialog.svelte'
  import DetailPanel from './views/DetailPanel.svelte'
  import DownloadList from './views/DownloadList.svelte'
  import Palette from './views/Palette.svelte'
  import RefreshDialog from './views/RefreshDialog.svelte'
  import RemoveDialog from './views/RemoveDialog.svelte'
  import RestartDialog from './views/RestartDialog.svelte'
  import SettingsDialog from './views/SettingsDialog.svelte'
  import Sidebar from './views/Sidebar.svelte'
  import TitleBar from './views/TitleBar.svelte'
  import Toasts from './views/Toasts.svelte'

  let searchField: HTMLInputElement
  const panel = $derived(store.panel)
  const detail = $derived(store.get(store.detailId))
  const title = $derived.by(() => {
    const [state, type] = [`nav.${store.filter}`, `type.${store.filter}`]
    return has(state) ? t(state) : has(type) ? t(type) : ''
  })
  const close = () => (store.panel = null)

  const isTyping = (target: EventTarget | null) =>
    target instanceof HTMLElement && target.matches('input, textarea, select')

  function onkeydown(event: KeyboardEvent) {
    // The physical key, so that shortcuts work with a Persian keyboard layout too.
    const key = event.ctrlKey && !event.altKey && !event.shiftKey ? event.code : ''
    if (key === 'KeyK' && (!panel || panel.name === 'palette')) {
      store.panel = panel ? null : { name: 'palette' }
    } else if (panel) return
    else if (key === 'KeyN') void store.addFromClipboard()
    else if (key === 'KeyV' && !isTyping(event.target)) void store.addFromClipboard()
    else if (key === 'KeyF') searchField.select()
    else if (key === 'Comma') store.panel = { name: 'settings', page: 'general' }
    else if (event.key === 'Escape') {
      if (store.search) store.search = ''
      else if (store.detailId !== null) store.closeDetails()
      else store.selected.clear()
      return
    } else return
    event.preventDefault()
  }
</script>

<svelte:window {onkeydown} />

<div class="flex h-full flex-col">
  <TitleBar />
  <div class="flex min-h-0 flex-1">
    <Sidebar />
    <div class="flex min-w-0 flex-1 rounded-ss-xl border-s border-t border-line bg-surface">
      <main class="flex min-w-0 flex-1 flex-col">
        <div class="flex items-center gap-2 px-5 pt-4 pb-3">
          <div class="min-w-24 flex-1">
            <h1 class="truncate text-xl font-semibold">{title}</h1>
            <p class="truncate text-sm text-muted">
              {store.selected.size > 1
                ? t('list.selected', { count: store.selected.size })
                : plural('list.count', store.visible.length)}
            </p>
          </div>
          <div class="relative w-56 min-w-28 shrink">
            <Search
              size={15}
              aria-hidden
              class="pointer-events-none absolute inset-y-0 start-2.5 my-auto text-muted"
            />
            <input
              bind:this={searchField}
              bind:value={store.search}
              aria-label={t('list.search')}
              placeholder={t('list.search')}
              class="field px-8!"
            />
            {#if store.search}
              <IconButton
                icon={X}
                size={14}
                label={t('list.clearSearch')}
                class="absolute inset-y-0 end-1 my-auto size-6!"
                onclick={() => {
                  store.search = ''
                  searchField.focus()
                }}
              />
            {/if}
          </div>
          <IconButton
            icon={StartAll}
            label={t('action.startAll')}
            disabled={!store.counts.has('paused')}
            onclick={() => store.run(api.startAll)}
          />
          <IconButton
            icon={PauseAll}
            label={t('action.pauseAll')}
            disabled={!store.counts.has('active')}
            onclick={() => store.run(api.pauseAll)}
          />
          <Button kind="primary" onclick={() => store.addFromClipboard()}>
            <Plus size={16} aria-hidden />{t('action.add')}
          </Button>
        </div>
        <DownloadList />
      </main>
      {#if detail}{#key detail.id}<DetailPanel item={detail} />{/key}{/if}
    </div>
  </div>
</div>

{#if panel?.name === 'add'}
  <AddDialog url={panel.url} onclose={close} />
{:else if panel?.name === 'settings'}
  <SettingsDialog page={panel.page} onclose={close} />
{:else if panel?.name === 'palette'}
  <!-- It may already have been replaced by what the user chose in it. -->
  <Palette onclose={() => store.panel?.name === 'palette' && close()} />
{:else if panel?.name === 'remove'}
  <RemoveDialog ids={panel.ids} onclose={close} />
{:else if panel?.name === 'refresh'}
  <RefreshDialog id={panel.id} onclose={close} />
{:else if panel?.name === 'restart'}
  <RestartDialog id={panel.id} onclose={close} />
{/if}
<Toasts />
