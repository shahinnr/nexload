<script lang="ts">
  import { tick } from 'svelte'
  import { droppedText } from './lib/drop'
  import { t } from './lib/i18n.svelte'
  import { store } from './lib/store.svelte'
  import AddDialog from './views/AddDialog.svelte'
  import BatchDialog from './views/BatchDialog.svelte'
  import CountdownDialog from './views/CountdownDialog.svelte'
  import ListPage from './views/ListPage.svelte'
  import Palette from './views/Palette.svelte'
  import RefreshDialog from './views/RefreshDialog.svelte'
  import RemoveDialog from './views/RemoveDialog.svelte'
  import RestartDialog from './views/RestartDialog.svelte'
  import SettingsDialog from './views/SettingsDialog.svelte'
  import Sidebar from './views/Sidebar.svelte'
  import StatisticsView from './views/StatisticsView.svelte'
  import TitleBar from './views/TitleBar.svelte'
  import Toasts from './views/Toasts.svelte'
  import WelcomeDialog from './views/WelcomeDialog.svelte'

  const panel = $derived(store.panel)
  let dragging = $state(false)

  /** Closes a dialog, unless another one has taken its place already. */
  const closing = (name: string) => () => {
    if (store.panel?.name === name) store.panel = null
  }

  const isTyping = (target: EventTarget | null) =>
    target instanceof HTMLElement && target.matches('input, textarea, select')

  async function search() {
    store.page = 'list'
    await tick()
    const field = document.getElementById('search')
    if (field instanceof HTMLInputElement) field.select()
  }

  function onkeydown(event: KeyboardEvent) {
    // The physical key, so that shortcuts work with a Persian keyboard layout too.
    const key = event.ctrlKey && !event.altKey && !event.shiftKey ? event.code : ''
    if (key === 'KeyK' && (!panel || panel.name === 'palette')) {
      store.panel = panel ? null : { name: 'palette' }
    } else if (panel) return
    else if (key === 'KeyN') void store.addFromClipboard()
    else if (key === 'KeyV' && !isTyping(event.target)) void store.addFromClipboard()
    else if (key === 'KeyF') void search()
    else if (key === 'Comma') store.panel = { name: 'settings', page: 'general' }
    else if (event.key === 'Escape') {
      if (store.search) store.search = ''
      else if (store.detailId !== null) store.closeDetails()
      else store.selected.clear()
      return
    } else return
    event.preventDefault()
  }

  // Without this, a dropped link would replace the program with its page.
  function ondragover(event: DragEvent) {
    if (isTyping(event.target)) return
    event.preventDefault()
    if (event.dataTransfer) event.dataTransfer.dropEffect = panel ? 'none' : 'copy'
    dragging = !panel
  }

  async function ondrop(event: DragEvent) {
    dragging = false
    if (isTyping(event.target)) return
    event.preventDefault()
    if (panel || !event.dataTransfer) return
    const text = await droppedText(event.dataTransfer)
    if (!(await store.addText(text))) store.toast({ kind: 'info', text: t('list.drop.none') })
  }
</script>

<svelte:window
  {onkeydown}
  {ondragover}
  {ondrop}
  ondragleave={(e) => e.relatedTarget === null && (dragging = false)}
/>

<div class="flex h-full flex-col">
  <TitleBar />
  <div class="flex min-h-0 flex-1">
    <Sidebar />
    <div
      class="relative flex min-w-0 flex-1 rounded-ss-xl border-s border-t border-line bg-surface"
    >
      {#if store.page === 'statistics'}<StatisticsView />{:else}<ListPage />{/if}
      {#if dragging}
        <div
          class="pointer-events-none absolute inset-0 flex animate-[fade_120ms] items-center justify-center rounded-ss-xl bg-surface/90"
        >
          <p class="rounded-2xl border-2 border-dashed border-accent px-10 py-8 text-lg font-semibold">
            {t('list.drop')}
          </p>
        </div>
      {/if}
    </div>
  </div>
</div>

{#if panel?.name === 'add'}
  <AddDialog url={panel.url} onclose={closing('add')} />
{:else if panel?.name === 'batch'}
  <BatchDialog text={panel.text} onclose={closing('batch')} />
{:else if panel?.name === 'settings'}
  <SettingsDialog page={panel.page} onclose={closing('settings')} />
{:else if panel?.name === 'palette'}
  <Palette onclose={closing('palette')} />
{:else if panel?.name === 'remove'}
  <RemoveDialog ids={panel.ids} onclose={closing('remove')} />
{:else if panel?.name === 'refresh'}
  <RefreshDialog id={panel.id} onclose={closing('refresh')} />
{:else if panel?.name === 'restart'}
  <RestartDialog id={panel.id} onclose={closing('restart')} />
{/if}
{#if !store.settings.welcomed && !panel}<WelcomeDialog />{/if}
{#if store.countdown}<CountdownDialog countdown={store.countdown} />{/if}
<Toasts />
