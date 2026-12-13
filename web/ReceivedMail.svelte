<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import type {Context} from './main'

  type Sender = {accountId:string;address:string;displayName:string}
  type Message = {id:string;subject:string}
  type Invite = {
    method:string;uid:string;summary:string;organizer:string;start:string;
    attendees:{address:string}[]
  }
  type MailMessage = {
    body:{invitation:Invite|null};
    allAttachments:{index:number;contentType?:string;content_type?:string;size:number}[]
  }
  type Received = {id:string; invitation:Invite; attachment?:number}
  let {context, changed}:{context:Context;changed:() => void} = $props()
  let available = $state(false)
  let senders = $state<Sender[]>([])
  let account = $state('')
  let invitations = $state<Received[]>([])
  let busy = $state(false)
  let message = $state('')
  let error = $state('')
  const submitted = $state<Record<string,string>>({})

  $effect(() => context.subscribeOptionalCapabilities?.(bindings => {
    available = Boolean(bindings['org.fuzzypeanut.mail.scheduling'])
    if (!available) { senders = []; account = ''; invitations = [] }
  }))

  async function mail<T>(path: string, body?: unknown): Promise<T> {
    if (!available) throw new Error('Mail is unavailable.')
    const response = await fetch('/api/v1/plugins/org.fuzzypeanut.mail' + path,{
      method:body === undefined ? 'GET' : 'POST',
      headers:{'X-FP-Organization':context.organization,...(body===undefined ? {} : {'Content-Type':'application/json'})},
      body:body===undefined ? undefined : JSON.stringify(body), credentials:'same-origin',
      redirect:'error',cache:'no-store',signal:context.signal
    })
    const payload = await response.json()
    if (!response.ok) throw new Error(payload.message ?? 'Mail could not complete the request.')
    return payload
  }

  async function task(work:() => Promise<void>) {
    if (busy) return
    busy = true
    message = ''
    error = ''
    try { await work() }
    catch(failure) { error = failure instanceof Error ? failure.message : 'The invitation action failed.' }
    finally { busy = false }
  }

  async function load() {
    senders = (await mail<{items:Sender[]}>('/scheduling/senders')).items
    const sender = senders.find(item => item.accountId === account) ?? senders[0]
    invitations = []
    if (!sender) { message = 'There is no authorized Mail account.'; return }
    account = sender.accountId
    const query = new URLSearchParams({view:'inbox',account,limit:'15'})
    const recent = (await mail<{items:Message[]}>('/messages?' + query)).items
    const received:Received[] = []
    for (const item of recent) {
      const data = await mail<MailMessage>('/message?id=' + encodeURIComponent(item.id))
      const invite = data.body.invitation
      if (invite?.method === 'REQUEST' && invite.attendees.some(person => person.address.toLowerCase() === sender.address.toLowerCase())) {
        const attachment = data.allAttachments.find(file =>
          (file.contentType ?? file.content_type) === 'text/calendar' && file.size <= 240 * 1024)
        received.push({id:item.id,invitation:invite,attachment:attachment?.index})
      }
    }
    if (!available) return
    invitations = received
    if (!received.length) message = 'No invitations in the 15 most recent Inbox messages.'
  }

  async function reply(received:Received, response:'accept'|'tentative'|'decline') {
    await mail('/invitation/respond',{message:received.id,response})
    submitted[received.id] = response
    message = 'Mail queued your response. Check Mail for delivery status.'
  }

  async function add(received:Received) {
    if (received.attachment === undefined) return
    const query = new URLSearchParams({message:received.id,index:String(received.attachment)})
    const file = await mail<{data:string;done:boolean;size:number;contentType:string}>('/attachment?' + query)
    if (!file.done || file.size > 240 * 1024 || file.contentType !== 'text/calendar') {
      throw new Error('The calendar attachment is unavailable.')
    }
    const ics = new TextDecoder('utf-8',{fatal:true}).decode(Uint8Array.from(atob(file.data), value => value.charCodeAt(0)))
    const preview = await context.request<{items:{uid:string;existing:unknown}[]}>('/import/preview',{
      method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({ics})
    })
    if (preview.items.length !== 1 || preview.items[0].uid !== received.invitation.uid) {
      throw new Error('The calendar attachment does not match this invitation.')
    }
    if (preview.items[0].existing) { message = 'This invitation is already in your personal calendar.'; return }
    await context.request('/import',{
      method:'POST',headers:{'Content-Type':'application/json','Idempotency-Key':crypto.randomUUID()},
      body:JSON.stringify({ics,decisions:{[received.invitation.uid]:{action:'create'}}})
    })
    message = 'The invitation was added to your personal calendar.'
    changed()
  }
</script>

{#if available}
  <section aria-label="Email invitations">
    <h3>Email invitations</h3>
    {#if senders.length > 1}
      <label>Mail account
        <select bind:value={account} onchange={() => invitations = []} disabled={busy}>
          {#each senders as sender (sender.accountId)}
            <option value={sender.accountId}>{sender.displayName} · {sender.address}</option>
          {/each}
        </select>
      </label>
    {/if}
    <Button disabled={busy} onclick={() => void task(load)}>Check Mail Inbox</Button>
    {#if error}<p role="alert">{error}</p>{/if}
    {#if message}<p role="status">{message}</p>{/if}
    {#each invitations as received (received.id)}
      <section>
        <h4>{received.invitation.summary || 'Meeting invitation'}</h4>
        <p>Organizer {received.invitation.organizer}</p>
        <Button disabled={busy || submitted[received.id] === 'accept'} onclick={() => void task(() => reply(received,'accept'))}>Accept</Button>
        <Button disabled={busy || submitted[received.id] === 'tentative'} onclick={() => void task(() => reply(received,'tentative'))}>Tentative</Button>
        <Button disabled={busy || submitted[received.id] === 'decline'} onclick={() => void task(() => reply(received,'decline'))}>Decline</Button>
        {#if received.attachment !== undefined}
          <Button disabled={busy} onclick={() => void task(() => add(received))}>Add to Calendar</Button>
        {/if}
      </section>
    {/each}
  </section>
{/if}
