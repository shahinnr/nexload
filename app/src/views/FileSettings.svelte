<script lang="ts">
  import Plus from '@lucide/svelte/icons/plus'
  import Trash from '@lucide/svelte/icons/trash-2'
  import { api } from '../lib/api'
  import { join, OTHER } from '../lib/files'
  import { number, t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import type { Category } from '../lib/types'
  import Button from '../ui/Button.svelte'
  import IconButton from '../ui/IconButton.svelte'
  import Switch from '../ui/Switch.svelte'
  import AfterOptions from './AfterOptions.svelte'
  import FolderField from './FolderField.svelte'
  import { categoryIcon } from './icons'

  const settings = $derived(store.settings)
  const save = (categories: Category[]) => store.saveSettings({ categories })
  const change = (id: string, values: Partial<Category>) =>
    save(settings.categories.map((c) => (c.id === id ? { ...c, ...values } : c)))

  function add() {
    const names = settings.categories.map((category) => category.name)
    const base = t('settings.category.new')
    let name = base
    for (let n = 2; names.includes(name); n++) name = `${base} ${number(n)}`
    const category = { id: crypto.randomUUID(), name, extensions: [], folder: '' }
    const rest = settings.categories.slice(0, -1)
    // "Other" stays the last.
    return save([...rest, category, settings.categories.at(-1)!])
  }

  const parseTypes = (text: string) => [
    ...new Set(text.toLowerCase().split(/[\s,;.*]+/).filter(Boolean)),
  ]

  async function browse(category: Category) {
    const base = settings.downloadFolder
    const folder = await api.pickFolder(join(base, category.folder))
    if (!folder) return
    // Moving the download folder then moves this one with it.
    const inside = folder.toLowerCase().startsWith(`${base.toLowerCase()}\\`)
    await change(category.id, { folder: inside ? folder.slice(base.length + 1) : folder })
  }
</script>

<Switch
  label={t('settings.sort')}
  hint={t('settings.sort.hint')}
  checked={settings.sortByType}
  onchange={(sortByType) => store.saveSettings({ sortByType })}
/>

<section class="space-y-2.5">
  <h3 class="text-sm font-medium text-muted">{t('settings.categories')}</h3>
  {#each settings.categories as category (category.id)}
    {@const name = store.categoryName(category)}
    {@const Icon = categoryIcon(category.id)}
    <details class="rounded-xl border border-line">
      <summary class="flex h-10 items-center gap-2.5 rounded-xl px-3 hover:bg-hover">
        <Icon size={16} class="shrink-0 text-muted" aria-hidden />
        <span class="shrink-0">{name}</span>
        <span dir="ltr" class="min-w-0 flex-1 truncate text-end text-sm text-muted">
          {category.extensions.join(' ')}
        </span>
      </summary>
      <div class="space-y-3 px-3 pt-1 pb-3.5">
        <label class="block space-y-1">
          <span class="text-sm font-medium text-muted">{t('settings.category.name')}</span>
          <input
            class="field"
            dir="auto"
            value={name}
            onchange={(e) => {
              const text = e.currentTarget.value.trim()
              if (text) void change(category.id, { name: text })
              else e.currentTarget.value = name
            }}
          />
        </label>
        {#if category.id === OTHER}
          <p class="text-sm text-muted">{t('settings.category.rest')}</p>
        {:else}
          <label class="block space-y-1">
            <span class="text-sm font-medium text-muted">{t('settings.category.types')}</span>
            <input
              dir="ltr"
              class="field"
              spellcheck="false"
              value={category.extensions.join(' ')}
              onchange={(e) =>
                change(category.id, { extensions: parseTypes(e.currentTarget.value) })}
            />
            <span class="block text-sm text-muted">{t('settings.category.types.hint')}</span>
          </label>
        {/if}
        <div class="space-y-1">
          <p class="text-sm font-medium text-muted">{t('settings.category.folder')}</p>
          <FolderField
            label={t('settings.category.folder')}
            value={category.folder}
            placeholder={settings.downloadFolder}
            onbrowse={() => browse(category)}
            onchange={(folder) => change(category.id, { folder })}
          />
          <p class="text-sm text-muted">{t('settings.category.folder.hint')}</p>
        </div>
        {#if category.id !== OTHER}
          <div class="flex justify-end">
            <IconButton
              icon={Trash}
              label={t('settings.category.remove', { name })}
              onclick={() => save(settings.categories.filter((c) => c.id !== category.id))}
            />
          </div>
        {/if}
      </div>
    </details>
  {/each}
  <Button onclick={add}><Plus size={15} aria-hidden />{t('settings.category.add')}</Button>
</section>

<section class="space-y-4">
  <h3 class="text-sm font-medium text-muted">{t('settings.after')}</h3>
  <AfterOptions value={settings.after} onchange={(after) => store.saveSettings({ after })} />
</section>
