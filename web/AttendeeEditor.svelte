<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import type { Context } from './main'
  import type { Attendee } from './dates'

  let { context, eventId, attendees = $bindable() }: { context: Context; eventId?: string; attendees?: Attendee[] } = $props()
  let address = $state('')
  let role = $state<Attendee['role']>('required')
  let available = $state(false)
  let suggestions = $state<{name: string; email: string}[]>([])
  let issue = $state('')
  let attempt = $state(0)
  let field: HTMLInputElement
  const issueId = $props.id()
  let responses = $state<Record<string, string>>({})
  let roster = $derived(attendees ?? [])

  $effect(() => {
    const id = eventId
    responses = {}
    if (!id) return
    const controller = new AbortController()
    context.request<{responses:Record<string, string>}>('/invitations?' + new URLSearchParams({eventId:id}), {signal:controller.signal})
      .then(result => { if (!controller.signal.aborted) responses = result.responses }).catch(() => {})
    return () => controller.abort()
  })

  $effect(() => context.subscribeOptionalCapabilities?.(bindings => {
    available = Boolean(bindings['org.fuzzypeanut.contacts.lookup'])
  }))

  $effect(() => {
    const query = address.trim()
    suggestions = []
    if (!available || query.length < 2 || query.length > 160) return
    const request = new AbortController()
    const timer = setTimeout(async () => {
      try {
        const response = await fetch('/api/v1/plugins/org.fuzzypeanut.contacts/suggestions?' + new URLSearchParams({q:query}), {
          headers: {'X-FP-Organization':context.organization},
          signal: AbortSignal.any([request.signal, context.signal])
        })
        if (response.ok) {
          const result = await response.json()
          if (!request.signal.aborted && Array.isArray(result.items)) suggestions = result.items.slice(0, 20)
        }
      } catch { /* Typed addresses remain available. */ }
    }, 250)
    return () => { clearTimeout(timer); request.abort() }
  })

  function complete(email: string) {
    return /^[^@\s,;<>"]+@[^@\s,;<>"]+$/.test(email) && email.length <= 254
  }

  function listed(email: string) {
    return roster.some(entry => entry.email.toLowerCase() === email.toLowerCase())
  }

  function add(email: string) {
    email = email.trim()
    issue = !complete(email) ? 'Enter an email address.'
      : listed(email) ? 'This attendee is already listed.'
      : roster.length >= 50 ? 'An event can have at most 50 attendees.' : ''
    if (issue) return
    attendees = [...roster, { email, role }]
    address = ''
  }

  // Called before the event is saved. Text left in the field is either taken over as an attendee, or it stops the
  // save: the event must not be saved without the person whom the member typed.
  export function takeOpenText() {
    const email = address.trim()
    if (email && !listed(email)) add(email)
    else { address = ''; issue = '' }
    if (!issue) return true
    issue = complete(email)
      ? 'The event is not saved yet. It already has 50 attendees, the most that an event can have. Remove an attendee or empty this field, then save again.'
      : 'The event is not saved yet. This field still contains text that is not a complete email address. Complete the address'
        + (available ? ', choose a contact' : '') + ' or empty the field, then save again.'
    attempt++
    field.focus()
    return false
  }
</script>

<fieldset>
  <legend>Attendees</legend>
  {#each roster as attendee, index (attendee.email)}
    <div class="row">
      <span>{attendee.email}</span>
      <select aria-label={'Role for ' + attendee.email} value={attendee.role} onchange={event => {
        const role = event.currentTarget.value as Attendee['role']
        attendees = roster.map((entry, position) => position === index ? {...entry, role} : entry)
      }}>
        <option value="required">Required</option><option value="optional">Optional</option>
      </select>
      <Button aria-label={'Remove ' + attendee.email} onclick={() => attendees = roster.filter(entry => entry !== attendee)}>Remove</Button>
    </div>
    <label>Organization account ID for {attendee.email}
      <input value={attendee.accountId ?? ''} placeholder="Optional for an in-app invitation"
        pattern={'[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}'}
        oninput={event => {
          const accountId = event.currentTarget.value.trim() || undefined
          attendees = roster.map((entry, position) => position === index ? {...entry, accountId} : entry)
        }} />
    </label>
    {#if attendee.accountId}
      <p>In-app invitation · {responses[attendee.accountId] ?? 'Awaiting response'}</p>
    {/if}
  {/each}
  <div class="row">
    <label>Attendee email or name <input bind:this={field} bind:value={address} maxlength="254"
      aria-invalid={issue ? 'true' : undefined} aria-describedby={issue ? issueId : undefined}
      oninput={() => issue = ''} onkeydown={event => {
      if (event.key === 'Enter') { event.preventDefault(); add(address) }
    }} /></label>
    <label>Attendee role <select bind:value={role}><option value="required">Required</option><option value="optional">Optional</option></select></label>
    <Button disabled={roster.length >= 50 || !address.trim()} onclick={() => add(address)}>Add</Button>
  </div>
  {#key attempt}{#if issue}<p id={issueId} role="alert">{issue}</p>{/if}{/key}
  {#if suggestions.length}
    <ul aria-label="Contact suggestions">
      {#each suggestions as suggestion}
        <li><Button disabled={roster.length >= 50} onclick={() => add(suggestion.email)}>{suggestion.name} · {suggestion.email}</Button></li>
      {/each}
    </ul>
  {/if}
  {#if roster.length}<p>Saving makes in-app invitations available to the listed organization accounts. Open the saved event to manage email delivery.</p>{/if}
</fieldset>

<style>
  fieldset { min-width:0; border:1px solid var(--border); border-radius:.35rem; }
  .row { display:flex; align-items:end; flex-wrap:wrap; gap:.5rem; margin-block:.35rem; }
  .row span { overflow-wrap:anywhere; }
  label { display:grid; gap:.2rem; }
  ul { padding-left:1rem; }
</style>
