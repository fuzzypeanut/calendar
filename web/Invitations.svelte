<script lang="ts">
  import { untrack } from 'svelte'
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import ReceivedMail from './ReceivedMail.svelte'
  import type { Context } from './main'

  type Response = 'awaitingResponse' | 'accepted' | 'declined' | 'tentative'
  type Invitation = {eventId:string; eventRevision:number; title:string; date:string; role:string; response:Response}
  let {context, changed, open = $bindable(true)}:{context:Context; changed:() => void; open?:boolean} = $props()
  let items = $state<Invitation[]>([])
  let error = $state('')
  let loading = $state(true)
  let replying = $state(false)
  const labels = {awaitingResponse:'Awaiting response', accepted:'Accepted', declined:'Declined', tentative:'Tentative'}
  const page = 100
  let more = $state(false)
  // Reads as many pages as are shown, or one further page.
  async function load(signal?: AbortSignal, further = false) {
    const wanted = items.length + (further ? 1 : 0)
    try {
      let read: Invitation[] = further ? items : []
      do {
        const last = read.at(-1)
        const query = last ? '?' + new URLSearchParams({after: last.date + '/' + last.eventId}) : ''
        const next = await context.request<Invitation[]>('/invitations' + query, {signal})
        read = [...read, ...next]
        more = next.length === page
      } while (more && read.length < wanted)
      items = read
    } catch {
      if (!signal?.aborted) error = 'Invitations could not be loaded.'
    } finally {
      loading = false
    }
  }
  $effect(() => {
    const controller = new AbortController()
    untrack(() => void load(controller.signal))
    return () => controller.abort()
  })
  async function reply(item: Invitation, response: Exclude<Response,'awaitingResponse'>) {
    replying = true
    error = ''
    try {
      await context.request('/invitations', {method:'POST', headers:{
        'Content-Type':'application/json', 'Idempotency-Key':crypto.randomUUID()
      }, body:JSON.stringify({eventId:item.eventId, eventRevision:item.eventRevision, response})})
      await load()
    } catch { error = 'The response could not be saved. Reopen invitations to check for changes.' }
    finally { replying = false }
  }
</script>

<Dialog bind:open title="Invitations">
  {#if error}<p role="alert">{error}</p>{/if}
  {#if loading}<p role="status">Loading invitations…</p>
  {:else if !items.length && !error}<p>No invitations.</p>{/if}
  {#each items as item (item.eventId)}
    <section>
      <h3>{item.title}</h3>
      <p>{item.date} · {item.role} · {labels[item.response]}</p>
      <Button disabled={replying || item.response === 'accepted'} onclick={() => reply(item,'accepted')}>Accept</Button>
      <Button disabled={replying || item.response === 'tentative'} onclick={() => reply(item,'tentative')}>Tentative</Button>
      <Button disabled={replying || item.response === 'declined'} onclick={() => reply(item,'declined')}>Decline</Button>
    </section>
  {/each}
  {#if more}<Button disabled={replying} onclick={() => load(undefined, true)}>Show more invitations</Button>{/if}
  <ReceivedMail {context} {changed} />
</Dialog>
