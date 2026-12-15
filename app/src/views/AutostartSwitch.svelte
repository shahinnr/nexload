<script lang="ts">
  import { api } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { store } from '../lib/store.svelte'
  import Switch from '../ui/Switch.svelte'

  // Windows keeps this, and its task manager can change it, so ask every time.
  let on = $state<boolean | null>(null)
  const load = () => void store.run(async () => (on = await api.autostart()))

  async function change(wanted: boolean) {
    if (await store.run(() => api.setAutostart(wanted))) on = wanted
  }
</script>

<div {@attach load}>
  <Switch
    label={t('settings.autostart')}
    hint={t('settings.autostart.hint')}
    checked={on === true}
    disabled={on === null}
    onchange={change}
  />
</div>
