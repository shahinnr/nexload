<script lang="ts">
  import { store } from '../lib/store.svelte'
  import Select from '../ui/Select.svelte'

  interface Props {
    id: string
    value: number
    onchange: (id: number) => void
  }
  let { id, value, onchange }: Props = $props()
</script>

<Select
  {id}
  class="w-full"
  value={String(value)}
  options={store.queues.map((queue) => [String(queue.id), store.queueName(queue)])}
  onchange={(queue) => onchange(Number(queue))}
/>
