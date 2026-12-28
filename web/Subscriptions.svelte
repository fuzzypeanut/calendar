<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import type {Context} from './main'

  type Item = {id:string;name:string;minutes:number;refreshedAt:string|null;lastError:string|null;paused?:boolean}
  type Change =
    | {operation:'add';id:string;name:string;url:string;minutes:number}
    | {operation:'interval';id:string;minutes:number}
    | {operation:'refresh'|'remove';id:string}
  let {context, changed, open = $bindable(true)}:{ context:Context; changed:() => void; open?:boolean } = $props()
  let items = $state<Item[]>([])
  let enabled = $state(false)
  let loading = $state(true)
  let pending = $state(false)
  let error = $state('')
  let name = $state('')
  let url = $state('')
  let minutes = $state(60)

  const errors: Record<string,string> = {
    destinationUnavailable:'The destination is no longer approved.',
    downloadFailed:'The last refresh could not download the calendar.',
    unsupportedCalendar:'The last refresh received an unsupported ICS file.',
  }

  async function load(signal?: AbortSignal) {
    const result = await context.request<{enabled:boolean;items:Item[]}>('/subscriptions', {signal})
    if (!signal?.aborted) {
      items = result.items
      enabled = result.enabled
      loading = false
    }
  }

  $effect(() => {
    const controller = new AbortController()
    void load(controller.signal).catch(() => {
      if (!controller.signal.aborted) { error = 'Subscriptions could not be loaded.'; loading = false }
    })
    return () => controller.abort()
  })

  async function save(operation: Change) {
    if (pending) return
    error = ''
    pending = true
    try {
      await context.request('/subscriptions', {
        method:'POST', headers:{'Content-Type':'application/json'},
        body:JSON.stringify(operation)
      })
      if (operation.operation === 'add') { name = ''; url = '' }
      await load()
      changed()
    } catch(failure) {
      error = failure instanceof Error ? failure.message : 'The subscription could not be changed.'
    } finally { pending = false }
  }

  function remove(item: Item) {
    if (confirm('Remove this subscribed calendar and its downloaded events?')) {
      void save({operation:'remove',id:item.id})
    }
  }

  async function refreshStatus() {
    if (pending) return
    try { await load(); changed() }
    catch { error = 'Subscription status could not be loaded.' }
  }
</script>

<Dialog bind:open title="Calendar subscriptions">
  {#if error}<p role="alert">{error}</p>{/if}
  {#if loading}
    <p role="status">Loading subscriptions…</p>
  {:else}
    {#if enabled}
      <form onsubmit={event => {
        event.preventDefault()
        void save({operation:'add',id:crypto.randomUUID(),name,url,minutes})
      }}>
        <label>Calendar name <input bind:value={name} required maxlength="80" /></label>
        <label>Approved HTTPS calendar URL <input bind:value={url} type="url" required maxlength="2048" /></label>
        <label>Refresh interval in minutes <input bind:value={minutes} type="number" min="15" max="10080" required /></label>
        <Button type="submit" primary disabled={pending}>Subscribe</Button>
      </form>
    {:else}
      <p>External calendar subscriptions are unavailable.</p>
    {/if}
    {#if items.length}
      <Button onclick={() => void refreshStatus()} disabled={pending}>Check refresh status</Button>
      <ul>
        {#each items as item (item.id)}
          <li>
            <strong>{item.name}</strong>
            <p>{item.refreshedAt ? 'Refreshed ' + new Date(item.refreshedAt).toLocaleString() : 'Waiting for first refresh'}</p>
            {#if item.paused}<p role="status">Refreshing is paused. If this lasts, ask your administrator.</p>{/if}
            {#if item.lastError}<p role="status">{errors[item.lastError] ?? 'The refresh failed.'}</p>{/if}
            <form onsubmit={event => { event.preventDefault(); void save({operation:'interval',id:item.id,minutes:item.minutes}) }}>
              <label>Refresh interval for {item.name} <input bind:value={item.minutes} type="number" min="15" max="10080" required /></label>
              <div class="actions">
                <Button type="submit" disabled={pending}>Save interval</Button>
                <Button onclick={() => void save({operation:'refresh',id:item.id})} disabled={pending || !enabled}>Refresh now</Button>
                <Button onclick={() => remove(item)} disabled={pending}>Remove</Button>
              </div>
            </form>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</Dialog>

<style>
  form { display:grid; gap:.65rem; margin-block-end:.75rem }
  label { display:grid; gap:.25rem }
  form :global(button) { justify-self:start }
  .actions { display:flex; flex-wrap:wrap; gap:.5rem }
  ul { max-height:36vh; overflow:auto; padding-inline-start:1.25rem }
  li + li { margin-block-start:.65rem }
</style>
