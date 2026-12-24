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

  function calendarName(lines:string[]) {
    const line = lines.find(line => /^X-WR-CALNAME[;:]/i.test(line))
    if (!line) return
    // Colons inside quoted parameters belong to the parameter, not the text.
    let quoted = false
    for (let i = 0; i < line.length; i++) {
      if (line[i] === '"') quoted = !quoted
      if (!quoted && line[i] === ':') {
        return line.slice(i + 1).replace(/\\([\\,;nN])/g, (_, c:string) =>
          c === 'n' || c === 'N' ? ' ' : c).trim().slice(0, 120)
      }
    }
  }

  // This file-level summary is informational only. The authorized service
  // response is the sole source of importable records and duplicate revisions.
  function exportSummary(ics:string) {
    const lines = ics.replace(/\r?\n[ \t]/g, '').split(/\r?\n/)
    const product = lines.find(line => /^PRODID:/i.test(line)) ?? ''
    const provider = /google calendar/i.test(product) ? 'Google Calendar'
      : /microsoft.*outlook/i.test(product) ? 'Outlook Calendar' : 'iCalendar'
    const name = calendarName(lines)
    const fields = new Set(lines.map(line => line.split(/[;:]/, 1)[0].toUpperCase()))
    const review:string[] = []
    if (lines.some(line => /^BEGIN:VALARM$/i.test(line))) review.push('Reminders')
    if (fields.has('ATTACH')) review.push('Attachments')
    if (fields.has('CATEGORIES')) review.push('Categories')
    if (fields.has('ORGANIZER')) review.push('Organizer identity')
    if (fields.has('ATTENDEE')) review.push('Attendee responses')
    if (fields.has('URL') || fields.has('CONFERENCE')) review.push('Event and conference links')
    if ([...fields].some(key => /^X-(GOOGLE|MICROSOFT)-/.test(key))) review.push('Provider-specific fields')
    // Only show this hint for Windows-style identifiers on authorized records.
    // The service alone resolves names and verifies any embedded transitions.
    const windowsZone = lines.some(line => {
      const id = /^(?:DTSTART|DTEND|EXDATE|RECURRENCE-ID)(?:;[^:;]*)*?;TZID="?([^";:]+)"?(?:;|:)/i.exec(line)?.[1]
      return id && (id.includes(' ') || /^UTC[+-]\d{2}$/.test(id))
    })
    return {provider, name, review, windowsZone}
  }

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
      const bytes = await file.arrayBuffer()
      try {
        source = new TextDecoder('utf-8', {fatal:true}).decode(bytes)
      } catch {
        error = 'Choose an ICS file encoded as UTF-8 to preserve event text.'
        return
      }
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
  <p>Choose one ICS export from Google Calendar, Outlook or another calendar app.</p>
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
    {@const summary = exportSummary(source)}
    <p role="status">Source reported by file · {summary.provider}{#if summary.name} · <bdi>{summary.name}</bdi>{/if}
      · {preview.length} {preview.length === 1 ? 'event' : 'events'} available</p>
    {#if summary.windowsZone}
      <p>Check local times and daylight-saving dates. Windows timezone names use the default IANA zone for each name.</p>
    {/if}
    {#if summary.review.length}
      <p>Review before importing. These fields do not transfer automatically.</p>
      <ul aria-label="Fields to review">
        {#each summary.review as field}<li>{field}</li>{/each}
      </ul>
    {/if}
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
  bdi { overflow-wrap:anywhere }
  li + li { margin-block-start:.55rem }
</style>
