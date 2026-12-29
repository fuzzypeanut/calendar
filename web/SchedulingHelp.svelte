<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import type { Context } from './main'
  import OmittedCalendars from './OmittedCalendars.svelte'
  import { addDays, midnight, slot, type Calendar, type Omissions } from './dates'

  let { context, day: initialDay, workingStart, workingEnd, close, schedule }: {
    context: Context; day: string; workingStart: string; workingEnd: string;
    close: () => void; schedule: (day: string, start: number, end: number) => void
  } = $props()
  type Interval = { kind: 'timed' | 'allDay'; start: string; end: string }
  let calendars = $state<Calendar[]>([])
  let selected = $state<string[]>([])
  let busy = $state<Interval[]>([])
  let omitted = $state<Omissions>({omitted: [], moreOmitted: false})
  let loading = $state(true)
  let unavailable = $state(false)
  let open = $state(true)
  let day = $state('')
  $effect(() => { day = initialDay })
  let duration = $state(30)
  const minutes = (value: string) => Number(value.slice(0, 2)) * 60 + Number(value.slice(3))
  let first = $derived(minutes(workingStart))
  let last = $derived(minutes(workingEnd))
  let choices = $derived.by(() => {
    if (loading || unavailable) return []
    const candidates: number[] = []
    for (let minute = first; minute + duration <= last; minute += 15) {
      const start = new Date(slot(day, minute)).getTime()
      const end = new Date(slot(day, minute + duration)).getTime()
      if (busy.every(item => item.kind === 'allDay'
        ? !(item.start <= day && item.end > day)
        : Date.parse(item.start) >= end || Date.parse(item.end) <= start)) candidates.push(minute)
    }
    return candidates
  })

  $effect(() => {
    if (!open) close()
  })

  $effect(() => {
    const controller = new AbortController()
    context.request<Calendar[]>('/calendars', {signal:controller.signal}).then(items => {
      if (!controller.signal.aborted) calendars = items.filter(calendar => !calendar.hidden)
    }).catch(() => {})
    return () => controller.abort()
  })

  $effect(() => {
    if (!day) return
    const end = addDays(day, 1)
    const query = new URLSearchParams({
      start: midnight(day).toISOString(), end: midnight(end).toISOString(), startDate: day, endDate: end, omitted: 'true'
    })
    const ids = [...selected]
    loading = true
    unavailable = false
    const controller = new AbortController()
    Promise.all((ids.length ? ids : ['']).map(id => {
      const params = new URLSearchParams(query)
      if (id) params.set('calendarId', id)
      return context.request<{items: Interval[]} & Omissions>('/availability?' + params, {signal:controller.signal})
    })).then(results => {
      if (controller.signal.aborted) return
      busy = results.flatMap(result => result.items)
      omitted = {omitted: results.flatMap(result => result.omitted), moreOmitted: results.some(result => result.moreOmitted)}
    }).catch(() => {
      if (!controller.signal.aborted) unavailable = true
    }).finally(() => {
      if (!controller.signal.aborted) loading = false
    })
    return () => controller.abort()
  })
</script>

<Dialog bind:open title="Scheduling assistance">
  <label>Meeting date <input type="date" value={day} onchange={event => { if (event.currentTarget.value) day = event.currentTarget.value }} /></label>
  <p>Working hours {workingStart}–{workingEnd}</p>
  <fieldset>
    <legend>Calendars to compare</legend>
    {#each calendars as calendar (calendar.id)}
      <label>
        <input type="checkbox" value={calendar.id} bind:group={selected} disabled={selected.length >= 8 && !selected.includes(calendar.id)} />
        {calendar.name}
      </label>
    {/each}
    <p>With no calendars selected, check all calendars you can access. Availability for a typed email address is unknown.</p>
  </fieldset>
  <label>Meeting duration
    <select bind:value={duration}><option value={15}>15 minutes</option><option value={30}>30 minutes</option>
      <option value={60}>1 hour</option><option value={90}>90 minutes</option></select>
  </label>
  {#if !loading && !unavailable}<OmittedCalendars {omitted} />{/if}
  {#if loading}<p role="status">Checking availability…</p>
  {:else if unavailable}<p role="alert">Availability could not be checked.</p>
  {:else if choices.length}
    <div class="slots" aria-label="Overlapping available times">
      {#each choices as choice (choice)}
        <Button onclick={() => schedule(day, choice, choice + duration)}>{slot(day, choice).slice(11,16)}</Button>
      {/each}
    </div>
  {:else}<p>No overlapping availability within working hours.</p>{/if}
</Dialog>

<style>
  fieldset { display:grid; gap:.25rem; margin-block:.5rem; }
  .slots { display:flex; flex-wrap:wrap; gap:.35rem; margin-top:.75rem; }
</style>
