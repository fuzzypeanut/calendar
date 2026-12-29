<script lang="ts">
  import { onMount } from 'svelte'
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import type { Context } from './main'
  import { addDays, dateKey, isAmbiguous, midnight, slot, timezone, timezoneLabel,
    type Reservation, type ResourceSchedule } from './dates'

  type Policy = { name: string; kind: 'room' | 'equipment'; open: boolean;
    maxMinutes: number; advanceDays: number; maxOccurrences: number }
  type Resource = Policy & { id: string; revision: number }
  type Busy = { start: string; end: string }

  let { context, selected, booking, changed, open = $bindable(true) }: {
    context: Context; selected: string; booking?: Reservation; changed: (day?: string) => void; open?: boolean
  } = $props()
  const defaults = (): Policy => ({
    name: '', kind: 'room', open: false, maxMinutes: 120, advanceDays: 90, maxOccurrences: 1
  })
  const managerPath = '/admin/resources'
  const local = new Intl.DateTimeFormat(undefined, {hour: 'numeric', minute: '2-digit'})
  let directory = $state<Resource[]>([])
  let managed = $state<Resource[]>()
  let managing = $state(false)
  let target = $state<Resource>()
  let policy = $state<Policy>(defaults())
  let resourceId = $state('')
  let selectedResource = $derived(directory.find(item => item.id === resourceId))
  let times = $state<ResourceSchedule>({
    start: '', end: '', timezone, startFold: 'earlier', endFold: 'earlier', count: 1, frequency: 'once'
  })
  let busy = $state<Busy[]>()
  let unavailable = $state(false)
  let reload = $state(0)
  let loading = $state(true)
  let saving = $state(false)
  let failure = $state('')
  let notice = $state('')
  let requestId = ''
  let lastRequest = ''
  const controller = new AbortController()

  async function directoryForMember(preferred?: string) {
    const {signal} = controller
    const resources = await context.request<Resource[]>('/resources', {signal})
    if (signal.aborted) return
    directory = resources
    resourceId = booking?.resourceId ?? resources.find(item => item.id === preferred)?.id ?? resources[0]?.id ?? ''
  }

  async function administration() {
    const {signal} = controller
    try {
      const items = await context.request<Resource[]>(managerPath, {signal})
      if (!signal.aborted) managed = items
    } catch {
      // Without a separately approved management route only the member view is available.
      managed = undefined
    }
  }

  onMount(() => {
    const now = new Date()
    const day = selected > dateKey(now) ? selected : dateKey(now)
    const start = day === dateKey(now) ? Math.max(540, 60 * (now.getHours() + 1)) : 540
    times = booking ? {...booking.schedule} : {...times, start: slot(day, start), end: slot(day, start + 60)}
    void directoryForMember().catch(() => failure = 'Could not load rooms and equipment.')
      .finally(() => loading = false)
    if (!booking) void administration()
    return () => controller.abort()
  })

  const day = $derived(times.start.slice(0, 10))
  $effect(() => {
    if (!selectedResource || managing || !day || (booking && !booking.canReschedule)) return
    const start = midnight(day)
    if (!Number.isFinite(+start)) return
    void reload
    const pending = new AbortController()
    busy = undefined
    unavailable = false
    const query = new URLSearchParams({
      resourceId, start: start.toISOString(), end: midnight(addDays(day, 1)).toISOString()
    })
    context.request<Busy[]>('/resources/availability?' + query, {signal: pending.signal}).then(
      rows => { if (!pending.signal.aborted) busy = rows },
      () => { if (!pending.signal.aborted) unavailable = true }
    )
    return () => pending.abort()
  })

  const explanations: Record<string, string> = {
    RESOURCE_BUSY: 'Already reserved for at least one of those times. Choose a different time.',
    RESOURCE_NAME_TAKEN: 'A resource with that name already exists.',
    RESOURCE_LIMIT: 'The resource directory is full.',
    BOOKING_LIMIT: 'You have 500 upcoming reservations. Cancel one that you no longer need.',
    RESOURCE_UNAVAILABLE: 'This resource is closed. Existing reservations can still be cancelled.',
    STALE_RESERVATION: 'The resource or reservation changed. Close this window and reopen it to refresh.',
    BOOKING_POLICY: 'Choose a future time within the booking limits. A series that has started can only be cancelled.',
    NONEXISTENT_LOCAL_TIME: 'A time in the reservation falls in a daylight-saving gap. Choose a different time.',
    ACCESS_DENIED: 'You no longer have permission to make this change.',
    INVALID_REQUEST: 'Check the time, duration and repeat settings.',
    OPERATION_OUTCOME_UNKNOWN: 'The result is uncertain. Retry without changing the form to check the same request.'
  }

  async function submit(path: string, change: Record<string, unknown>, revision?: number) {
    if (saving) return
    saving = true
    notice = failure = ''
    const body = JSON.stringify(change)
    if (path + body !== lastRequest) {
      requestId = crypto.randomUUID()
      lastRequest = path + body
    }
    try {
      const result = await context.request<{id: string; revision: number}>(path, {
        method: 'POST', body, headers: {
          'Content-Type': 'application/json', 'Idempotency-Key': requestId,
          ...(revision ? {'If-Match': '"' + revision + '"'} : {})
        }
      })
      lastRequest = ''
      return result
    } catch (error) {
      const code = error instanceof Error ? error.message : ''
      failure = explanations[code] ?? 'The change could not be saved. Check the details and try again.'
      reload++
      if (code === 'STALE_RESERVATION') changed()
    } finally {
      saving = false
    }
  }

  function choose(id: string) {
    target = managed?.find(item => item.id === id)
    if (target) {
      const {name, kind, open, maxMinutes, advanceDays, maxOccurrences} = target
      policy = {name, kind, open, maxMinutes, advanceDays, maxOccurrences}
    } else policy = defaults()
    failure = notice = ''
  }

  async function updateResource() {
    const change = target ? {operation:'update', id:target.id, revision:target.revision} : {operation:'create'}
    const result = await submit(managerPath, {...change, resource:policy}, target?.revision)
    if (!result) return
    changed()
    loading = true
    managing = false
    try {
      await Promise.all([directoryForMember(result.id), administration()])
      notice = policy.open ? 'Available for booking.' : 'Saved. Closed to new reservations.'
    } catch {
      failure = 'The resource was saved. Reopen the directory to refresh it.'
    } finally { loading = false }
  }

  function seconds(value: string) {
    return value.length === 16 ? value + ':00' : value
  }

  async function reserve() {
    if (!selectedResource) return
    const schedule = {...times, start:seconds(times.start), end:seconds(times.end),
      count:times.frequency === 'once' ? 1 : times.count}
    const change = booking ? {operation:'update', id:booking.id, revision:booking.revision} : {operation:'create'}
    if (await submit('/bookings', {...change, resourceId, resourceRevision:selectedResource.revision, schedule}, booking?.revision)) {
      changed(day)
      open = false
    }
  }

  async function cancel() {
    if (!booking || !confirm('Release this reservation and all remaining occurrences?')) return
    if (await submit('/bookings', {operation:'cancel', id:booking.id, resourceId, revision:booking.revision}, booking.revision)) {
      changed()
      open = false
    }
  }
</script>

<Dialog bind:open title="Rooms and equipment">
  {#if failure}<p role="alert">{failure}</p>{/if}
  {#if notice}<p role="status">{notice}</p>{/if}
  {#if loading}
    <p role="status">Loading resources…</p>
  {:else if managing && managed}
    <form onsubmit={event => { event.preventDefault(); void updateResource() }}>
      <fieldset disabled={saving}>
        <legend>Manage resources</legend>
        <label>Resource
          <select value={target?.id ?? ''} onchange={event => choose(event.currentTarget.value)}>
            <option value="">Add a resource</option>
            {#each managed as item (item.id)}
              <option value={item.id}>{item.name}{item.open ? '' : ' (closed)'}</option>
            {/each}
          </select>
        </label>
        <label>Name <input bind:value={policy.name} maxlength="100" required /></label>
        <label>Type
          <select bind:value={policy.kind}>
            <option value="room">Room</option>
            <option value="equipment">Equipment</option>
          </select>
        </label>
        <label>Maximum minutes per booking <input type="number" min="1" max="1440" bind:value={policy.maxMinutes} required /></label>
        <label>Days in advance <input type="number" min="1" max="366" bind:value={policy.advanceDays} required /></label>
        <label>Maximum occurrences <input type="number" min="1" max="52" bind:value={policy.maxOccurrences} required /></label>
        <p>Set the maximum to 1 for single bookings only.</p>
        <label class="check"><input type="checkbox" bind:checked={policy.open} /> Open for booking by Calendar members in this organization</label>
        <p>Closing a resource keeps existing reservations.</p>
        <div class="actions">
          <Button type="submit" primary disabled={saving}>Save resource</Button>
          <Button onclick={() => { managing = false; failure = '' }}>Back to booking</Button>
        </div>
      </fieldset>
    </form>
  {:else}
    {#if booking}
      <h3>{booking.name}</h3>
      <p>{booking.schedule.count > 1 ? 'Changes apply to the whole series.' : 'This is your reservation.'}</p>
    {/if}
    {#if booking && !booking.canCancel}
      <p>No remaining time to release.</p>
    {:else if booking && !booking.canReschedule}
      <p>Only reservations that have yet to start on an open resource can be rescheduled.</p>
    {:else if directory.length && (!booking || selectedResource)}
      <form onsubmit={event => { event.preventDefault(); void reserve() }}>
        <fieldset disabled={saving}>
          <legend>{booking ? 'Reschedule' : 'Make a reservation'}</legend>
          {#if !booking}
            <label>Room or equipment
              <select bind:value={resourceId} onchange={() => { times.frequency = 'once'; times.count = 1; failure = notice = '' }}>
                {#each directory as item (item.id)}
                  <option value={item.id}>{item.name} · {item.kind === 'room' ? 'Room' : 'Equipment'}</option>
                {/each}
              </select>
            </label>
          {/if}
          {#if selectedResource}
            <p>Up to {selectedResource.maxMinutes} minutes, within {selectedResource.advanceDays} days.
              {selectedResource.maxOccurrences === 1 ? 'Single bookings only.' : 'Up to ' + selectedResource.maxOccurrences + ' occurrences.'}</p>
            <label>Reservation start <input type="datetime-local" bind:value={times.start} required /></label>
            <label>Reservation end <input type="datetime-local" bind:value={times.end} required /></label>
            <p>Times in {timezoneLabel(times.timezone)}</p>
            {#if isAmbiguous(times.start, times.timezone)}
              <label>Repeated start time <select bind:value={times.startFold}>
                <option value="earlier">First occurrence</option><option value="later">Second occurrence</option>
              </select></label>
            {/if}
            {#if isAmbiguous(times.end, times.timezone)}
              <label>Repeated end time <select bind:value={times.endFold}>
                <option value="earlier">First occurrence</option><option value="later">Second occurrence</option>
              </select></label>
            {/if}
            {#if selectedResource.maxOccurrences > 1 || times.frequency !== 'once'}
              <label>Repeat
                <select bind:value={times.frequency} onchange={() => { if (times.count < 2) times.count = 2 }}>
                  <option value="once">Does not repeat</option>
                  <option value="daily">Daily</option>
                  <option value="weekly">Weekly</option>
                </select>
              </label>
              {#if times.frequency !== 'once'}
                <label>Occurrences <input type="number" min="2" max={selectedResource.maxOccurrences} bind:value={times.count} required /></label>
              {/if}
            {/if}
            {#if day}
              <section aria-label="Resource availability" aria-live="polite">
                <strong>Busy on {day} · {timezoneLabel(timezone)}</strong>
                {#if unavailable}
                  <p>Availability could not be loaded.</p>
                {:else if busy}
                  {#each busy as span}
                    <p>{local.format(new Date(span.start))} – {local.format(new Date(span.end))}</p>
                  {:else}
                    <p>No reservations on this day.</p>
                  {/each}
                {:else}
                  <p>Checking availability…</p>
                {/if}
              </section>
            {/if}
            <div class="actions">
              <Button primary type="submit" disabled={saving}>{booking ? 'Save reservation' : 'Reserve'}</Button>
            </div>
          {/if}
        </fieldset>
      </form>
    {:else if booking}
      <p>This resource is closed. You can still cancel your reservation.</p>
    {:else if !failure}
      <p>No rooms or equipment are available for booking.</p>
    {/if}
    {#if booking}
      {#if booking.canCancel}
        <Button disabled={saving} onclick={() => void cancel()}>Cancel reservation</Button>
      {/if}
    {:else if managed}
      <Button disabled={saving} onclick={() => { choose(''); managing = true }}>Manage resources</Button>
    {/if}
  {/if}
</Dialog>

<style>
  fieldset { display:grid; gap:.65rem; border:0; padding:0; margin:0 0 .65rem; min-inline-size:0 }
  legend { font-weight:600; padding:0; margin-bottom:.65rem }
  p { margin:0; overflow-wrap:anywhere }
  p[role] { margin-bottom:.75rem }
  label { display:grid; gap:.25rem; min-width:0 }
  input, select { min-inline-size:0; max-inline-size:100% }
  .check { display:flex; gap:.5rem; align-items:start }
  .actions { display:flex; flex-wrap:wrap; gap:.5rem }
  section { border-inline-start:3px solid var(--accent); padding-inline-start:.65rem; max-height:8rem; overflow:auto }
</style>
