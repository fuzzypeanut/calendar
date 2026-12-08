<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import type {Calendar} from './dates'
  import type {Context} from './main'

  type Item = {uid:string; title:string; date:string; exceptions:number; existing:{revision:number; title:string}|null}
  let {context, calendars, changed, open = $bindable(true)}:
    {context:Context; calendars:Calendar[]; changed:() => void; open?:boolean} = $props()
  let target = $state('')
  let file = $state<File>()
  let source = $state('')
  let preview = $state<Item[]>()
  let choices = $state<Record<string,'skip'|'replace'>>({})
  let busy = $state(false)
  let error = $state('')
  let requestId = ''

  function reset() {
    preview = undefined
    source = ''
    choices = {}
    error = ''
    requestId = ''
  }

  async function review() {
    if (!file || busy) return
    reset()
    if (file.size > 240 * 1024) {
      error = 'Choose an ICS file no larger than 240 KiB.'
      return
    }
    busy = true
    try {
      source = await file.text()
      const result = await context.request<{items:Item[]}>('/import/preview', {
        method:'POST', headers:{'Content-Type':'application/json'},
        body:JSON.stringify({calendarId:target || null, ics:source})
      })
      preview = result.items
      choices = Object.fromEntries(result.items.filter(item => item.existing).map(item => [item.uid,'skip']))
      requestId = crypto.randomUUID()
    } catch (failure) {
      error = failure instanceof Error ? failure.message : 'The calendar could not be previewed.'
    } finally {
      busy = false
    }
  }

  async function commit() {
    if (!preview || busy) return
    busy = true
    error = ''
    try {
      const decisions = Object.fromEntries(preview.map(item => [item.uid, item.existing
        ? choices[item.uid] === 'replace' ? {action:'replace',revision:item.existing.revision} : {action:'skip'}
        : {action:'create'}]))
      await context.request('/import', {
        method:'POST', headers:{'Content-Type':'application/json','Idempotency-Key':requestId},
        body:JSON.stringify({calendarId:target || null, ics:source, decisions})
      })
      changed()
      open = false
    } catch (failure) {
      error = failure instanceof Error ? failure.message : 'The calendar could not be imported.'
    } finally {
      busy = false
    }
  }
</script>

<Dialog bind:open title="Import calendar">
  <form onsubmit={event => { event.preventDefault(); void review() }}>
    <label>Destination
      <select bind:value={target} onchange={reset} disabled={busy}>
        <option value="">Personal</option>
        {#each calendars.filter(calendar => calendar.access === 'owner' && !calendar.readOnly) as calendar (calendar.id)}
          <option value={calendar.id}>{calendar.name}</option>
        {/each}
      </select>
    </label>
    <label>ICS file
      <input type="file" accept=".ics,text/calendar" disabled={busy}
        onchange={event => { file = event.currentTarget.files?.[0]; reset() }} />
    </label>
    <Button type="submit" disabled={!file || busy}>Preview import</Button>
  </form>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if preview}
    <ul aria-label="Events to import">
      {#each preview as item (item.uid)}
        <li>
          <strong>{item.title}</strong> · {item.date}
          {#if item.exceptions} · {item.exceptions} recurrence exceptions{/if}
          {#if item.existing}
            <label>Existing event {item.existing.title}
              <select bind:value={choices[item.uid]} disabled={busy} onchange={() => requestId = crypto.randomUUID()}>
                <option value="skip">Keep existing</option>
                <option value="replace">Replace existing</option>
              </select>
            </label>
          {/if}
        </li>
      {/each}
    </ul>
    <Button primary disabled={busy} onclick={() => void commit()}>Import selected events</Button>
  {/if}
</Dialog>

<style>
  form { display:grid; gap:.65rem; margin-block-end:.75rem }
  label { display:grid; gap:.25rem }
  form :global(button) { justify-self:start }
  ul { max-height:40vh; overflow:auto; padding-inline-start:1.25rem }
  li + li { margin-block-start:.55rem }
</style>
