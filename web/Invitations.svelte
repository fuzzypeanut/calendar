<script lang="ts">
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
  async function load(signal?: AbortSignal) {
    try {
      items = await context.request<Invitation[]>('/invitations', {signal})
    } catch {
      if (!signal?.aborted) error = 'Invitations could not be loaded.'
    } finally {
      loading = false
    }
  }
  $effect(() => {
    const controller = new AbortController()
    void load(controller.signal)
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
  <ReceivedMail {context} {changed} />
</Dialog>
