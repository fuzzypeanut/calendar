<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import type { Context } from './main'
  import type { Event } from './dates'

  type Sender = { accountId: string; address: string; displayName: string }
  type Message = { operationId:string; accountId:string; method:'REQUEST'|'CANCEL'; recipients:string[]; subject:string; calendar:string }
  type Status = 'queued'|'scheduled'|'sending'|'relayed'|'failed'|'unknown'|'cancelled'
  type Operation = { submission: {status:Status; errorCode:string|null} }
  type EmailResponse = {attendee:string; response:string; occurrence:string; provenance:'unverified-email'}
  type Prepared = { operations:Message[]; organizer?:{accountId:string; cancelled:boolean}; responses:EmailResponse[] }
  let {context, event}: {context:Context; event:Event} = $props()
  let available = $state(false)
  let senders = $state<Sender[]>([])
  let account = $state('')
  let operations = $state<Message[]>([])
  let responses = $state<EmailResponse[]>([])
  let states = $state<Record<string, Operation['submission'] | 'missing'>>({})
  let cancelled = $state(false)
  let busy = $state(false)
  let notice = $state('')
  const labels: Record<Status,string> = {
    queued:'Pending', scheduled:'Pending', sending:'Pending', relayed:'Accepted by the submission server',
    failed:'Failed', unknown:'Possibly sent', cancelled:'Not sent (cancelled in Mail)'
  }

  $effect(() => context.subscribeOptionalCapabilities?.(bindings => {
    available = Boolean(bindings['org.fuzzypeanut.mail.scheduling'])
    if (!available) { senders = []; states = {} }
  }))

  async function mail<T>(path:string, body?:unknown):Promise<T> {
    if (!available) throw new Error('Mail scheduling is unavailable.')
    const response = await fetch('/api/v1/plugins/org.fuzzypeanut.mail/scheduling' + path, {
      method:body === undefined ? 'GET' : 'POST',
      headers:{'X-FP-Organization':context.organization, ...(body===undefined?{}:{'Content-Type':'application/json'})},
      body:body===undefined?undefined:JSON.stringify(body), signal: context.signal
    })
    if (response.ok) return response.json()
    const payload = await response.json().catch(() => ({}))
    if (response.status === 404 && payload.code === 'OPERATION_NOT_FOUND') throw new Error('OPERATION_NOT_FOUND')
    throw new Error(payload.message ?? 'Mail could not complete this action.')
  }

  async function load() {
    const prepared = await context.request<Prepared>('/mail-scheduling?eventId=' + event.id)
    operations = prepared.operations
    responses = prepared.responses
    if (prepared.organizer) {
      account = prepared.organizer.accountId
      cancelled = prepared.organizer.cancelled
    }
  }

  async function update(message:Message) {
    try {
      const status = await mail<Operation>('/message?operation=' + message.operationId)
      states[message.operationId] = status.submission
    } catch (error) {
      if (error instanceof Error && error.message === 'OPERATION_NOT_FOUND') states[message.operationId] = 'missing'
      else throw error
    }
  }

  async function task(operation:() => Promise<void>) {
    busy = true
    notice = ''
    try { await operation() }
    catch (failure) { notice = failure instanceof Error ? failure.message : 'The scheduling action failed.' }
    finally { busy = false }
  }

  async function checkMail() {
    await load()
    const result = await mail<{items:Sender[]}>('/senders')
    senders = result.items
    if (!account && senders.length === 1) account = senders[0].accountId
    for (const message of operations.slice(0,50)) await update(message)
  }

  async function send(method:'REQUEST'|'CANCEL') {
    const sender = senders.find(candidate => candidate.accountId === account)
    if (!sender) return
    if (method === 'CANCEL' && !confirm('Send cancellation messages to the invited attendees?')) return
    const result = await context.request<{operations:Message[]}>('/mail-scheduling',{
      method:'POST', headers:{'Content-Type':'application/json'},
      body:JSON.stringify({eventId:event.id,revision:event.revision,accountId:sender.accountId,address:sender.address,method})
    })
    await load()
    for (const message of result.operations) {
      try { states[message.operationId] = (await mail<Operation>('/messages',message)).submission }
      catch (failure) { notice = failure instanceof Error ? failure.message : 'A scheduling message could not be submitted.' }
    }
  }

  async function resume(message:Message, resubmit:boolean, ambiguous=false) {
    if (ambiguous && !confirm('Mail may have already sent this message. Resubmit and risk a duplicate?')) return
    states[message.operationId] = (await (resubmit
      ? mail<Operation>('/message/resubmit?operation=' + message.operationId, {confirmPossibleDuplicate:ambiguous})
      : mail<Operation>('/messages',message))).submission
  }

  function current(message:Message) {
    const sequence = Number(message.calendar.match(/\r\nSEQUENCE:(\d+)\r\n/)?.[1])
    return message.method === 'CANCEL' ? sequence === event.revision + 1
      : !cancelled && sequence === event.revision
  }

  async function replies() {
    let {after} = await context.request<{after:string}>('/mail-replies')
    let applied = 0
    for (let page=0; page<5; page++) {
      const {items,next} = await mail<{items:unknown[];next:string}>('/replies?after=' + encodeURIComponent(after) + '&limit=50')
      if (!items.length) break
      const committed: {after:string;applied:number} = await context.request('/mail-replies',{
        method:'POST', headers:{'Content-Type':'application/json'}, body:JSON.stringify({after,next,items})
      })
      after = committed.after
      applied += committed.applied
      if (items.length < 50) break
    }
    await load()
    notice = applied === 1 ? 'Applied one unverified email response.' : 'Applied ' + applied + ' unverified email responses.'
  }
</script>

<fieldset>
  <legend>Email invitations</legend>
  {#if !available}
    <p>Mail scheduling is unavailable.</p>
  {:else}
    <Button disabled={busy} onclick={() => task(checkMail)}>Check Mail accounts and delivery</Button>
    <Button disabled={busy} onclick={() => task(replies)}>Check email replies</Button>
    {#if senders.length}
      <label>Sending account
        <select bind:value={account}>
          <option value="">Select an account</option>
          {#each senders as sender (sender.accountId)}
            <option value={sender.accountId}>{sender.displayName || sender.address} · {sender.address}</option>
          {/each}
        </select>
      </label>
      <Button disabled={busy || !account || cancelled} onclick={() => task(() => send('REQUEST'))}>
        {operations.length ? 'Send update' : 'Send invitations'}
      </Button>
      <Button disabled={busy || !account || cancelled || !operations.length} onclick={() => task(() => send('CANCEL'))}>Send cancellation</Button>
    {/if}
  {/if}
  {#if notice}<p role="status">{notice}</p>{/if}
  {#each operations as item (item.operationId)}
    {@const status = states[item.operationId]}
    <div>
      {item.recipients[0]} · {item.method === 'CANCEL' ? 'Cancellation' : 'Invitation'} ·
      {status === 'missing' ? 'No status found in Mail' : status ? labels[status.status] : 'Check Mail for delivery status'}
      {#if status && status !== 'missing' && status.errorCode}<span>({status.errorCode})</span>{/if}
      {#if available && current(item) && status === 'missing' && senders.some(sender => sender.accountId === item.accountId)}
        <Button disabled={busy} onclick={() => task(() => resume(item,false))}>Submit saved message</Button>
      {:else if available && current(item) && status && status !== 'missing' && (status.status === 'failed' || status.status === 'unknown')}
        <Button disabled={busy} onclick={() => task(() => resume(item,true,status.status==='unknown'))}>Resubmit</Button>
      {/if}
    </div>
  {/each}
  {#each responses as entry}
    <p>{entry.attendee} · {entry.response}{entry.occurrence ? ' · ' + entry.occurrence : ''} · unverified email</p>
  {/each}
</fieldset>
