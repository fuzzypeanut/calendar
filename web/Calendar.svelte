<script lang="ts">
  import { onMount, tick } from 'svelte'
  import Icon from './CalendarIcon.svelte'
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import Menu from '../../design-system/src/Menu.svelte'
  import Toolbar from '../../design-system/src/Toolbar.svelte'
  import CalendarSharing from './CalendarSharing.svelte'
  import AttendeeEditor from './AttendeeEditor.svelte'
  import SchedulingHelp from './SchedulingHelp.svelte'
  import Invitations from './Invitations.svelte'
  import ImportCalendar from './ImportCalendar.svelte'
  import Subscriptions from './Subscriptions.svelte'
  import OmittedCalendars from './OmittedCalendars.svelte'
  import Resources from './Resources.svelte'
  import ConnectedDevices from './ConnectedDevices.svelte'
  import MailScheduling from './MailScheduling.svelte'
  import RepeatEditor from './RepeatEditor.svelte'
  import TimezonePicker from './TimezonePicker.svelte'
  import type { Context } from './main'
  import {
    addDays, dateKey, days, interval, isAmbiguous, midnight, monthStart, moveMonth,
    overlaps, slot, timedLayout, timezone, timezoneLabel, wallTime, weekStart, type Calendar, type Details, type Event, type Omissions, type Reservation, type View
  } from './dates'

  import { explain } from './faults'
  import { readEvents } from './range'

  type Preferences = {start: number; end: number; showTime: boolean; inherited?: boolean; locked?: boolean; source?: 'server' | 'organization'; unsaved?: boolean}

  type Scope = 'series' | 'occurrence' | 'following'

  type Change =
    | { operation: 'create'; details: Details }
    | { operation: 'update'; id: string; revision: number; details: Details; scope?: Scope; occurrence?: string }
    | { operation: 'delete'; id: string; revision: number; scope?: Scope; occurrence?: string }

  let { context }: { context: Context } = $props()
  const views: View[] = ['day', 'week', 'month', 'agenda']
  const hours = Array.from({ length: 24 }, (_, i) => i)
  const today = dateKey(new Date())
  const monthLabel = new Intl.DateTimeFormat(undefined, { month: 'long', year: 'numeric' })
  const dayLabel = new Intl.DateTimeFormat(undefined, { weekday: 'short', month: 'short', day: 'numeric' })
  const clock = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' })
  let selected = $state(today)
  let view = $state<View>(matchMedia('(max-width: 820px)').matches ? 'day' : 'week')
  let manualView = false
  onMount(() => {
    const compact = matchMedia('(max-width: 820px)')
    const syncDefault = () => { if (!manualView) view = compact.matches ? 'day' : 'week' }
    compact.addEventListener('change', syncDefault)
    return () => compact.removeEventListener('change', syncDefault)
  })
  let now = $state(new Date())
  let schedulePane = $state<HTMLElement>()
  let preferences = $state(false)
  let assistance = $state(false)
  let invitationInbox = $state(false)
  const preferenceKey = $derived('fp.calendar.schedule.' + context.organization + '.' + (context.user?.actorId ?? ''))
  let workingStart = $state('09:00')
  let workingEnd = $state('17:00')
  let inheritedHours = $state(true)
  let hoursLocked = $state(false)
  let hoursSource = $state<Preferences['source']>()
  let showTime = $state(true)
  let preferenceStart = $state('09:00')
  let preferenceEnd = $state('17:00')
  let preferenceIndicator = $state(true)
  let preferenceBusy = $state(true)
  let preferenceError = $state('')
  let importOpen = $state(false)
  let subscriptionsOpen = $state(false)
  let exportOpen = $state(false)
  let exportCalendar = $state('')
  let exportBusy = $state(false)
  let exportError = $state('')
  let reminderMessages = $state<{key: string; title: string}[]>([])
  let acknowledged = new Set<string>()
  let reminderEntries = $state<Event[]>([])
  let reminderGaps = $state<string[]>([])
  let calendarOptions = $state(false)
  let pendingInvitations = $state<number>()
  let moreInvitations = $state(false)
  let searchOpen = $state(false)
  let searchField = $state<HTMLInputElement>()
  let searchToggle = $state<HTMLElement>()
  async function toggleSearch() {
    searchOpen = !searchOpen
    if (searchOpen) {
      await tick()
      searchField?.focus()
    } else {
      search = ''
      searchToggle?.querySelector('button')?.focus()
    }
  }
  $effect(() => {
    if (invitationInbox) return
    const controller = new AbortController()
    pendingInvitations = undefined
    context.request<{response: string}[]>('/invitations', {signal: controller.signal})
      .then(items => {
        if (controller.signal.aborted) return
        pendingInvitations = items.filter(item => item.response === 'awaitingResponse').length
        // The first page holds the 100 earliest invitations. There may be more.
        moreInvitations = items.length === 100
      }).catch(() => {})
    return () => controller.abort()
  })

  const minutes = (value: string) => Number(value.slice(0, 2)) * 60 + Number(value.slice(3))

  const timeInput = (value: number) => String(Math.floor(value / 60)).padStart(2, '0')
    + ':' + String(value % 60).padStart(2, '0')

  function applyPreferences(saved: Preferences) {
    workingStart = timeInput(saved.start)
    workingEnd = timeInput(saved.end)
    inheritedHours = saved.inherited === true
    hoursLocked = saved.locked === true
    hoursSource = saved.source
    showTime = saved.showTime
  }

  function storePreferences(change: Preferences, initialize = false, inherit = false) {
    return context.request<Preferences>('/preferences', {
      method: 'POST', headers: {'Content-Type': 'application/json'},
      body: JSON.stringify({...change, initialize, inherit: inherit && !hoursLocked, indicatorOnly: hoursLocked && !initialize})
    })
  }

  async function loadPreferences(key: string, signal: AbortSignal) {
    preferenceError = ''
    preferenceBusy = true
    try {
      let saved = await context.request<Preferences | null>('/preferences', {signal})
      if (signal.aborted) return
      // A lock refuses personal hours, so the earlier browser choice stays in this browser until it is unlocked.
      if ((!saved || (saved.unsaved && !saved.locked)) && context.user?.actorId) {
        let stored
        try { stored = JSON.parse(localStorage.getItem(key) ?? 'null') } catch { /* Local storage is optional. */ }
        if (stored && /^([01]\d|2[0-3]):[0-5]\d$/.test(stored.start)
          && /^([01]\d|2[0-3]):[0-5]\d$/.test(stored.end) && stored.start < stored.end) {
          saved = await storePreferences({start: minutes(stored.start), end: minutes(stored.end), showTime: stored.showTime !== false}, true)
          try { localStorage.removeItem(key) } catch { /* Local storage is optional. */ }
        }
      }
      if (!signal.aborted) applyPreferences(saved ?? {start:540, end:1020, showTime:true, inherited:true})
    } catch { if (!signal.aborted) preferenceError = 'Working hours could not be loaded.' }
    finally { if (!signal.aborted) preferenceBusy = false }
  }

  $effect(() => {
    const key = preferenceKey
    const controller = new AbortController()
    void loadPreferences(key, controller.signal)
    return () => controller.abort()
  })

  $effect(() => {
    try {
      acknowledged = new Set(JSON.parse(localStorage.getItem(preferenceKey + '.dismissed') ?? '[]'))
    } catch { /* Calendar remains usable with browser storage disabled. */ }
    // Reminders fall due on whole minutes, so the clock ticks on each minute boundary (rescheduled from the
    // current time, so a timer that fires early or late corrects itself).
    let timer: ReturnType<typeof setTimeout>
    const tick = () => {
      now = new Date()
      timer = setTimeout(tick, 60000 - Date.now() % 60000)
    }
    timer = setTimeout(tick, 60000 - Date.now() % 60000)
    return () => clearTimeout(timer)
  })

  $effect(() => {
    if (!schedulePane || (view !== 'day' && view !== 'week')) return
    const pane = schedulePane
    const position = selected === today ? new Date().getHours() * 60 + new Date().getMinutes() : minutes(workingStart)
    const frame = requestAnimationFrame(() => pane.scrollTop = Math.max(0, (position - 45) * .8))
    return () => cancelAnimationFrame(frame)
  })

  $effect(() => {
    void revision
    const day = dateKey(now)
    const dayBefore = addDays(day, -1)
    const end = addDays(day, 8)
    const refresh = new AbortController()
    readEvents<Event>(context.request, dayBefore, end, '', refresh.signal).then(({events, missing}) => {
      if (refresh.signal.aborted) return
      reminderEntries = events.filter(event => event.details.reminders?.length)
      reminderGaps = missing
    }).catch(() => { if (!refresh.signal.aborted) reminderEntries = [] })
    return () => refresh.abort()
  })

  $effect(() => {
    const timestamp = +now
    reminderMessages = reminderEntries.flatMap(event => {
      const start = event.start ? Date.parse(event.start) : +midnight(event.details.when.start)
      return (event.details.reminders ?? []).flatMap(offset => {
        const due = start - offset * 60000
        const key = event.id + '/' + start + '/' + offset
        return due <= timestamp && due > timestamp - 3600000 && !acknowledged.has(key)
          ? [{key, title: event.details.title}] : []
      })
    }).slice(0, 20)
  })

  function dismissReminder(key: string) {
    acknowledged.add(key)
    reminderMessages = reminderMessages.filter(reminder => reminder.key !== key)
    try { localStorage.setItem(preferenceKey + '.dismissed', JSON.stringify([...acknowledged].slice(-250))) } catch {}
  }

  async function openSchedule(meeting: boolean) {
    if (preferenceBusy) return
    const key = preferenceKey
    await loadPreferences(key, new AbortController().signal)
    if (key !== preferenceKey || preferenceError) return
    if (meeting) { calendarOptions = false; assistance = true; return }
    preferenceStart = workingStart
    preferenceEnd = workingEnd
    preferenceIndicator = showTime
    preferences = true
  }

  async function savePreferences(reset = false) {
    if (preferenceBusy || (!reset && (!preferenceStart || !preferenceEnd || preferenceStart >= preferenceEnd))) return
    const inherit = reset || (inheritedHours && preferenceStart === workingStart && preferenceEnd === workingEnd)
    preferenceBusy = true
    preferenceError = ''
    try {
      applyPreferences(await storePreferences({
        start: minutes(reset ? workingStart : preferenceStart), end: minutes(reset ? workingEnd : preferenceEnd),
        showTime: preferenceIndicator
      }, false, inherit))
      preferences = false
    } catch { preferenceError = 'Working hours could not be saved. Try again.' }
    finally { preferenceBusy = false }
  }
  function openExport() {
    exportCalendar = ''
    exportError = ''
    exportOpen = true
  }

  async function downloadCalendar() {
    if (exportBusy) return
    exportBusy = true
    exportError = ''
    try {
      // A calendar that does not fit into one file arrives in parts. Each part is a complete file.
      const parts: Blob[] = []
      let after: string | undefined
      do {
        const query = new URLSearchParams({parts:'true'})
        if (exportCalendar) query.set('calendarId', exportCalendar)
        if (after) query.set('after', after)
        const response = await fetch('/api/v1/plugins/org.fuzzypeanut.calendar/export?' + query, {
          headers:{'X-FP-Organization': context.organization}, credentials:'same-origin',
          redirect:'error', cache:'no-store', signal:context.signal
        })
        if (!response.ok || !response.headers.get('Content-Type')?.startsWith('text/calendar')) {
          throw new Error('Export failed')
        }
        const part = await response.blob()
        parts.push(part)
        const next = (await part.slice(0, 512).text()).match(/^X-FUZZYPEANUT-NEXT:([0-9a-f-]{36})\r$/m)?.[1]
        if (next && next === after) throw new Error('Export failed')
        after = next
      } while (after)
      for (const [index, part] of parts.entries()) {
        const url = URL.createObjectURL(part)
        const link = document.createElement('a')
        link.href = url
        link.download = parts.length === 1 ? 'calendar.ics' : 'calendar-' + (index + 1) + '-of-' + parts.length + '.ics'
        link.click()
        setTimeout(() => URL.revokeObjectURL(url), 1000)
        await new Promise(resolve => setTimeout(resolve, 200))
      }
      exportOpen = false
    } catch {
      exportError = 'The calendar could not be exported. Check your access and try again.'
    } finally {
      exportBusy = false
    }
  }

  let range = $derived(interval(selected, view))
  let visibleDays = $derived(days(range.start, range.count))
  let miniDays = $derived(days(weekStart(monthStart(selected)), 42))
  let entries = $state<Event[]>([])
  let missingDays = $state<string[]>([])
  let reservations = $state<Reservation[]>([])
  let booking = $state<Reservation>()
  let bookingOpen = $state(false)
  let reservationError = $state(false)

  function reservationEntry(item: Reservation): Event {
    return {
      id: item.id, revision: item.revision, start: item.start, end: item.end, editable: false, booking: item,
      details: {
        title: 'Reserved · ' + item.name, description: '', location: item.name,
        when: {kind: 'timed', start: item.start, end: item.end, timezone: 'UTC',
          startFold: 'earlier', endFold: 'earlier'}
      }
    }
  }
  let allCalendars = $state<Calendar[]>([])
  // Calendars that others share and that the member has left out of their own views.
  let leftOut = $derived(allCalendars.filter(calendar => calendar.hidden))
  let calendars = $derived(allCalendars.filter(calendar => !calendar.hidden))
  let omitted = $state<Omissions>({omitted: [], moreOmitted: false})
  let leaving = $state(false)
  let leaveError = $state('')
  let hidden = $state<string[]>([])
  let calendarEditor = $state(false)
  let sharingCalendar = $state<Calendar>()
  let sharingOpen = $state(false)
  let viewing = $state<Event>()
  let viewOpen = $state(false)
  let customActors = $state('')
  let calendarName = $state('')
  let calendarColor = $state('#23716c')
  let calendarError = $state('')
  let calendarRequest = ''
  let calendarIdentity = ''
  let calendarSaving = $state(false)
  let calendarRefresh = $state(0)
  const held = $derived(reservations.map(reservationEntry))
  let displayed = $derived([...entries.filter(event => !hidden.includes(event.details.calendarId ?? '')),
    ...held.filter(event => !hidden.includes('') && event.details.title.toLowerCase().includes(search.trim().toLowerCase()))])
  let calendarNames = $derived(new Map(calendars.map(calendar => [calendar.id, calendar])))
  let eventsByDay = $derived.by(() => new Map(visibleDays.map(day => [day, displayed.filter(event => overlaps(event, day))])))
  let loading = $state(false)
  let error = $state('')
  let editorError = $state('')
  let guests = $state<AttendeeEditor>()
  // Text left in the attendee field belongs to one opened editor and must not reach the next event.
  let editorOpened = $state(0)
  let revision = $state(0)
  let open = $state(false)
  let quick = $state<HTMLElement>()
  let expanded = $state(false)
  let busy = $state(false)
  let editing = $state<Event>()
  let scope = $state<Scope>('series')
  const editorId = $props.id()
  let search = $state('')
  let draft = $state<Details>(empty(today, 540))
  let requestKey = ''
  let requestBody = ''
  let drag = $state<{ event: Event; resize: boolean }>()
  let selection = $state<{ day: string; start: number; end: number; pointer: number }>()

  $effect(() => {
    const { start, end } = range
    void revision
    const filter = search.trim()
    const reading = new AbortController()
    loading = true
    error = ''
    entries = []
    missingDays = []
    omitted = {omitted: [], moreOmitted: false}
    readEvents<Event>(context.request, start, end, filter, reading.signal).then(
      result => {
        if (reading.signal.aborted) return
        entries = result.events
        missingDays = result.missing
        omitted = result
      },
      failure => { if (!reading.signal.aborted) error = message(failure) }
    ).finally(() => { if (!reading.signal.aborted) loading = false })
    return () => reading.abort()
  })

  $effect(() => {
    void revision
    const controller = new AbortController()
    const query = new URLSearchParams({
      start: midnight(range.start).toISOString(), end: midnight(range.end).toISOString()
    })
    reservations = []
    reservationError = false
    context.request<Reservation[]>('/bookings?' + query, {signal: controller.signal}).then(
      items => { if (!controller.signal.aborted) reservations = items },
      () => { if (!controller.signal.aborted) reservationError = true }
    )
    return () => controller.abort()
  })

  $effect(() => {
    void calendarRefresh
    let current = true
    context.request<Calendar[]>('/calendars').then(
      result => { if (current) allCalendars = result },
      failure => { if (current) calendarError = message(failure) }
    )
    return () => { current = false }
  })

  async function leaveOut(calendarId: string, hidden: boolean) {
    if (leaving) return
    leaving = true
    leaveError = ''
    try {
      await context.request('/shares/hidden', { method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ calendarId, hidden }) })
      calendarRefresh++
      revision++
    } catch (failure) {
      leaveError = message(failure)
    } finally {
      leaving = false
    }
  }

  function toggleCalendar(id: string) {
    hidden = hidden.includes(id) ? hidden.filter(value => value !== id) : [...hidden, id]
  }

  function newCalendar() {
    calendarName = ''
    calendarColor = '#23716c'
    calendarError = ''
    calendarRequest = ''
    calendarEditor = true
  }

  async function saveCalendar() {
    calendarSaving = true
    calendarError = ''
    const intent = JSON.stringify([calendarName.trim(), calendarColor])
    if (intent !== calendarRequest) {
      calendarRequest = intent
      calendarIdentity = crypto.randomUUID()
    }
    try {
      await context.request('/calendars', { method: 'POST', headers: {
        'Content-Type': 'application/json', 'Idempotency-Key': calendarIdentity
      }, body: JSON.stringify({ id: calendarIdentity, name: calendarName, color: calendarColor }) })
      calendarRefresh++
      calendarEditor = false
    } catch (failure) {
      calendarError = message(failure)
    } finally {
      calendarSaving = false
    }
  }

  $effect(() => {
    if (open && !expanded && quick) {
      quick.showPopover()
      quick.querySelector('input')?.focus()
    }
  })

  function message(failure: unknown) {
    return explain(failure, 'Calendar could not complete the request.')
  }

  function navigate(direction: number) {
    selected = view === 'month' ? moveMonth(selected, direction) : addDays(selected, range.count * direction)
  }

  function empty(day: string, minutes: number, end = minutes + 60): Details {
    return { title: '', description: '', location: '', when: {
      kind: 'timed', start: slot(day, minutes), end: slot(day, end),
      timezone, startFold: 'earlier', endFold: 'earlier'
    }}
  }

  function create(day: string, minutes?: number, end?: number, allDay = false) {
    editing = undefined
    editorOpened++
    customActors = ''
    scope = 'series'
    editorError = ''
    requestBody = ''
    expanded = false
    draft = empty(day, minutes ?? 540, end)
    if (allDay) draft.when = { kind: 'allDay', start: day, end: addDays(day, 1) }
    open = true
  }

  // PRD 0042: Create meeting, contributed to the Contacts contact view. The Shell hands over only the contact's
  // email address and name, untrusted like typed input; they only pre-fill the new-event composer, and nothing is saved
  // until the member chooses Save.
  onMount(() => {
    const action = context.action
    if (action?.handler !== 'create-meeting') return
    const text = (value: unknown, limit: number) => typeof value === 'string' ? value.trim().slice(0, limit) : ''
    const email = text(action.values.email, 254)
    const name = text(action.values.displayName, 200)
    create(today)
    draft.title = name ? 'Meeting with ' + name : ''
    if (/^[^\s@]+@[^\s@]+$/.test(email)) draft.attendees = [{ email, role: 'required' }]
    expanded = true
  })

  function edit(event: Event) {
    if (event.booking) {
      booking = event.booking
      bookingOpen = true
      return
    }
    if (event.editable === false) {
      viewing = event
      viewOpen = true
      return
    }
    editing = event
    editorOpened++
    editorError = ''
    requestBody = ''
    expanded = true
    chooseScope(event.occurrence ? 'occurrence' : 'series')
    open = true
  }

  function chooseScope(value: Scope) {
    scope = value
    if (!editing) return
    const details = value === 'series' ? editing.seriesDetails ?? editing.details : editing.details
    draft = JSON.parse(JSON.stringify(details))
    if (value === 'following' && editing.seriesDetails?.repeat) {
      draft.repeat = JSON.parse(JSON.stringify(editing.seriesDetails.repeat))
    }
    if (value === 'occurrence') {
      delete draft.repeat
      draft.attendees = editing.seriesDetails?.attendees
    }
    customActors = draft.visibility?.kind === 'custom' ? draft.visibility.actors.join(', ') : ''
  }

  function eventKey(event: Event, index: number) {
    return event.id + (event.editable === false ? ':' + index : event.occurrence ?? '')
  }

  function toggleAllDay(allDay: boolean) {
    const day = draft.when.start.slice(0, 10)
    draft.when = allDay ? { kind: 'allDay', start: day, end: addDays(day, 1) } : empty(day, 540).when
  }

  async function write(change: Change) {
    const body = JSON.stringify(change)
    if (requestBody !== body) {
      requestBody = body
      requestKey = crypto.randomUUID()
    }
    const headers: Record<string, string> = { 'Content-Type': 'application/json', 'Idempotency-Key': requestKey }
    if (change.operation !== 'create') headers['If-Match'] = '"' + change.revision + '"'
    await context.request('/events', { method: 'POST', headers, body })
    requestBody = ''
    revision++
  }

  async function save(remove = false) {
    if (!remove && guests && !guests.takeOpenText()) return
    busy = true
    editorError = ''
    try {
      const details = $state.snapshot(draft)
      if (details.visibility?.kind === 'custom') {
        details.visibility.actors = customActors.split(/[\s,]+/).filter(Boolean)
      }
      if (details.when.kind === 'timed') {
        if (details.when.start.length === 16) details.when.start += ':00'
        if (details.when.end.length === 16) details.when.end += ':00'
      }
      if (editing) {
        if (!remove && details.calendarId && hidden.includes(details.calendarId)) toggleCalendar(details.calendarId)
        const { id, revision } = editing
        const target = scope === 'series' ? { id, revision } : { id, revision, scope, occurrence: editing.occurrence }
        await write(remove ? { operation: 'delete', ...target } : { operation: 'update', ...target, details })
      } else {
        await write({ operation: 'create', details })
        if (hidden.includes(details.calendarId ?? '')) toggleCalendar(details.calendarId ?? '')
      }
      open = false
    } catch (failure) {
      editorError = message(failure)
    } finally {
      busy = false
    }
  }

  function minuteAt(pointer: MouseEvent, column: HTMLElement) {
    const bounds = column.getBoundingClientRect()
    return Math.max(0, Math.min(1410, Math.floor((pointer.clientY - bounds.top) / bounds.height * 48) * 30))
  }

  function startSelection(pointer: PointerEvent, day: string) {
    if (pointer.button !== 0 || pointer.pointerType === 'touch' || !(pointer.target as HTMLElement).closest('.slot')) return
    const column = pointer.currentTarget as HTMLElement
    const minute = minuteAt(pointer, column)
    column.setPointerCapture(pointer.pointerId)
    selection = { day, start: minute, end: minute, pointer: pointer.pointerId }
  }

  function moveSlotFocus(key: KeyboardEvent, index: number) {
    if (key.key !== 'ArrowUp' && key.key !== 'ArrowDown') return
    key.preventDefault()
    const next = index + (key.key === 'ArrowUp' ? -1 : 1)
    const column = (key.currentTarget as HTMLElement).parentElement
    column?.querySelectorAll<HTMLButtonElement>('.slot')[next]?.focus()
  }

  function moveSelection(pointer: PointerEvent) {
    if (selection?.pointer === pointer.pointerId) selection.end = minuteAt(pointer, pointer.currentTarget as HTMLElement)
  }

  function endSelection(pointer: PointerEvent) {
    if (selection?.pointer !== pointer.pointerId) return
    const { day, start, end } = selection
    selection = undefined
    create(day, Math.min(start, end), Math.max(start, end) + 30)
  }

  function beginDrag(pointer: DragEvent, event: Event, resize = false) {
    pointer.dataTransfer?.setData('text/plain', event.id)
    drag = { event, resize }
  }

  async function drop(pointer: DragEvent, day: string, minute?: number) {
    pointer.preventDefault()
    if (!drag || busy) return
    const { event, resize } = drag
    drag = undefined
    const when = event.details.when
    let next: Details['when']
    if (when.kind === 'allDay' && !resize) {
      const duration = Math.round((Date.parse(when.end) - Date.parse(when.start)) / 86400000)
      next = { kind: 'allDay', start: day, end: addDays(day, duration) }
    } else if (when.kind === 'timed' && event.start && event.end) {
      const instant = Date.parse(event.start)
      const duration = Date.parse(event.end) - instant
      const shown = new Date(instant)
      const minuteOfDay = shown.getHours() * 60 + shown.getMinutes()
      const target = slot(day, (minute ?? minuteOfDay) + (resize ? 30 : 0))
      const moved = new Date(target)
      if (slot(dateKey(moved), moved.getHours() * 60 + moved.getMinutes()) !== target) {
        error = 'This time does not exist on the selected date.'
        return
      }
      const [start, startFold] = resize ? [when.start, when.startFold] : wallTime(+moved, when.timezone)
      const [end, endFold] = wallTime(+moved + (resize ? 0 : duration), when.timezone)
      next = { ...when, start, startFold, end, endFold }
    } else return
    busy = true
    error = ''
    try {
      await write({ operation: 'update', id: event.id, revision: event.revision,
        ...(event.occurrence ? { scope: 'occurrence', occurrence: event.occurrence } : {}),
        details: { ...event.details, when: next } })
    } catch (failure) {
      error = message(failure)
    } finally {
      busy = false
    }
  }

  function displayTime(event: Event) {
    return event.start && event.end ? clock.format(new Date(event.start)) + ' – ' + clock.format(new Date(event.end)) : 'All day'
  }
</script>

{#snippet eventButton(event: Event)}
  <button class="event" class:tentative={event.details.status === 'tentative'}
    style:--event-color={calendarNames.get(event.details.calendarId ?? '')?.color ?? 'var(--accent)'} draggable={event.editable !== false} onclick={() => edit(event)}
    ondragstart={(pointer) => beginDrag(pointer, event)} ondragend={() => drag = undefined}
    aria-label={event.details.title + ', ' + displayTime(event) + (event.details.availability === 'free' ? ' · Free' : '') + (event.details.status === 'tentative' ? ' · Tentative' : '')}>
    <strong>{event.details.title}</strong>
    <span>{displayTime(event)}{event.details.availability === 'free' ? ' · Free' : ''}{event.details.status === 'tentative' ? ' · Tentative' : ''}</span>
  </button>
{/snippet}

{#snippet newEvent()}
  <Button primary class="create-event" onclick={() => create(selected)}><Icon name="plus" /> New event</Button>
{/snippet}

{#snippet calendarNavigation()}
  <nav class="calendar-navigation" aria-label="Calendar navigation">
    <Button variant="tertiary" onclick={() => { calendarOptions = false; invitationInbox = true }}>
      <Icon name="inbox" /> Invitations
      {#if pendingInvitations}<span class="count" aria-label={pendingInvitations + (moreInvitations ? ' or more' : '') + ' pending'}>{pendingInvitations}{moreInvitations ? '+' : ''}</span>{/if}
    </Button>
    <Button variant="tertiary" disabled={preferenceBusy} onclick={() => openSchedule(true)}>
      <Icon name="meeting" /> Find a meeting time
    </Button>
    <Button variant="tertiary" onclick={() => { calendarOptions = false; booking = undefined; bookingOpen = true }}>
      <Icon name="room" /> Rooms and equipment
    </Button>
  </nav>
      <div class="mini-title">
        <strong>{monthLabel.format(midnight(selected))}</strong>
        <Button variant="tertiary" data-icon-only aria-label="Previous month" onclick={() => selected = moveMonth(selected, -1)}><Icon name="previous" /></Button>
        <Button variant="tertiary" data-icon-only aria-label="Next month" onclick={() => selected = moveMonth(selected, 1)}><Icon name="next" /></Button>
      </div>
      <div class="mini" aria-label="Mini-calendar">
        {#each ['M', 'T', 'W', 'T', 'F', 'S', 'S'] as weekday}<span aria-hidden="true">{weekday}</span>{/each}
        {#each miniDays as day (day)}
          <button class:outside={day.slice(0, 7) !== selected.slice(0, 7)}
            aria-label={dayLabel.format(midnight(day))} aria-pressed={day === selected}
            aria-current={day === today ? 'date' : undefined} onclick={() => { selected = day; calendarOptions = false }}>{Number(day.slice(8))}</button>
        {/each}
      </div>
      <div class="calendar-list">
        <div class="collection-heading">
          <h2>My calendars</h2>
          <Button variant="tertiary" data-icon-only aria-label="New calendar" title="New calendar"
            onclick={() => { calendarOptions = false; newCalendar() }}><Icon name="plus" /></Button>
        </div>
        {#if calendarError && !calendarEditor}<p role="alert">{calendarError}</p>{/if}
        <label><input type="checkbox" checked={!hidden.includes('')} onchange={() => toggleCalendar('')} /> Personal</label>
        {#each calendars as calendar (calendar.id)}
          <div class="calendar-entry">
            <label><input type="checkbox" checked={!hidden.includes(calendar.id)} onchange={() => toggleCalendar(calendar.id)} />
              <span class="color" style:background={calendar.color}></span>{calendar.name}</label>
            {#if !calendar.readOnly && (calendar.access === 'owner' || calendar.access === 'manager')}
              <Button variant="tertiary" aria-label={'Share ' + calendar.name} onclick={() => { calendarOptions = false; sharingCalendar = calendar; sharingOpen = true }}>Share</Button>
            {/if}
            {#if calendar.access !== 'owner'}
              <Button variant="tertiary" disabled={leaving} aria-label={'Remove ' + calendar.name + ' from my calendars'}
                onclick={() => leaveOut(calendar.id, true)}>Remove</Button>
            {/if}
          </div>
        {/each}
        {#if leaveError}<p role="alert">{leaveError}</p>{/if}
        {#if leftOut.length}
          <h2>Removed shared calendars</h2>
          {#each leftOut as calendar (calendar.id)}
            <div class="calendar-entry">
              <span>{calendar.name}</span>
              <Button variant="tertiary" disabled={leaving} aria-label={'Show ' + calendar.name + ' again'}
                onclick={() => leaveOut(calendar.id, false)}>Show again</Button>
            </div>
          {/each}
        {/if}
      </div>
{/snippet}

<section class="calendar" aria-label="Calendar">
  <aside class="calendar-sidebar" aria-label="Calendar sidebar">
    {@render newEvent()}
    {@render calendarNavigation()}
  </aside>
  <div class="workspace">
    <header class="workspace-header">
      <Toolbar label="Date navigation">
        <Button class="sidebar-toggle" variant="tertiary" data-icon-only aria-label="Browse calendars"
          title="Browse calendars" aria-haspopup="dialog" onclick={() => calendarOptions = true}><Icon name="panel" /></Button>
        <Button onclick={() => selected = dateKey(new Date())}>Today</Button>
        <div class="period-arrows">
          <Button variant="tertiary" data-icon-only aria-label="Previous period" onclick={() => navigate(-1)}><Icon name="previous" /></Button>
          <Button variant="tertiary" data-icon-only aria-label="Next period" onclick={() => navigate(1)}><Icon name="next" /></Button>
        </div>
        <h1>{view === 'month' ? monthLabel.format(midnight(selected)) : dayLabel.format(midnight(range.start))}{view === 'week' || view === 'agenda' ? ' – ' + dayLabel.format(midnight(addDays(range.end, -1))) : ''}</h1>
        <select class="fp-input" aria-label="View" bind:value={view} onchange={() => manualView = true}>
          {#each views as item}<option value={item}>{item[0].toUpperCase() + item.slice(1)}</option>{/each}
        </select>
        <span bind:this={searchToggle}>
          <Button variant="tertiary" data-icon-only aria-label="Search events" title="Search events"
            aria-expanded={searchOpen} onclick={() => void toggleSearch()}><Icon name="search" /></Button>
        </span>
        <Menu label="Calendar settings" iconOnly>
          {#snippet trigger()}<Icon name="settings" />{/snippet}
          <Button variant="tertiary" onclick={() => openSchedule(false)} disabled={preferenceBusy}>Working hours</Button>
          <Button variant="tertiary" onclick={() => importOpen = true}>Import calendar</Button>
          <Button variant="tertiary" onclick={openExport}>Export calendar</Button>
          <Button variant="tertiary" onclick={() => subscriptionsOpen = true}>Subscriptions</Button>
          <ConnectedDevices {context} calendars={calendars.filter(calendar => ['owner', 'manager', 'editor', 'full'].includes(calendar.access))} />
        </Menu>
      </Toolbar>
      {#if preferenceError && !preferences}<p role="alert">{preferenceError}</p>{/if}
      {#if searchOpen}
        <div class="search-row">
          <input class="fp-input" type="search" aria-label="Find in date range" placeholder="Find in date range"
            maxlength="160" bind:this={searchField} bind:value={search}
            onkeydown={event => { if (event.key === 'Escape') { event.preventDefault(); void toggleSearch() } }} />
          <Button variant="tertiary" onclick={() => void toggleSearch()}>Close search</Button>
        </div>
      {/if}
      <div class="mobile-create">{@render newEvent()}</div>
    </header>
    {#if error}<div role="alert" class="fp-status error" data-kind="error">{error} <Button onclick={() => revision++}>Reload</Button></div>{/if}
    {#if missingDays.length}<p role="alert" class="fp-status" data-kind="error">
      Events that are too large to show together are missing on {missingDays.join(', ')}. Search for an event to see it.
    </p>{/if}
    {#if reminderGaps.length}<p role="status" class="fp-status">
      Reminders do not appear for {reminderGaps.join(', ')}: those days have too many events to read together.
    </p>{/if}
    <OmittedCalendars {omitted} />
    {#if reservationError}<div role="alert" class="fp-status" data-kind="error">
      Reservations could not be loaded. <Button onclick={() => revision++}>Reload reservations</Button>
    </div>{/if}
    {#if loading}<p class="loading" role="status">Loading events…</p>{/if}
    {#if view === 'month'}
      <div class="month">
        {#each ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'] as weekday}<strong class="weekday">{weekday}</strong>{/each}
        {#each visibleDays as day (day)}
          <div class="month-day" role="group" aria-label={dayLabel.format(midnight(day))}
            class:outside={day.slice(0, 7) !== selected.slice(0, 7)}
            ondragover={pointer => pointer.preventDefault()} ondrop={pointer => drop(pointer, day)}>
            <button class:current={day === today} aria-label={'New all-day event on ' + day} onclick={() => create(day, undefined, undefined, true)}>{Number(day.slice(8))}</button>
            {#each eventsByDay.get(day) ?? [] as event, index (eventKey(event, index))}{@render eventButton(event)}{/each}
          </div>
        {/each}
      </div>
    {:else if view === 'agenda'}
      <div class="agenda">
        {#each visibleDays.filter(day => eventsByDay.get(day)?.length) as day (day)}
          <section><h3>{dayLabel.format(midnight(day))}</h3>
            {#each eventsByDay.get(day) ?? [] as event, index (eventKey(event, index))}{@render eventButton(event)}{/each}
          </section>
        {:else}
          {#if !loading && !error}<p>No events in this date range.</p>{/if}
        {/each}
      </div>
    {:else}
      <div class="scroll" bind:this={schedulePane}>
        <div class="schedule" style:--days={visibleDays.length}>
          <div class="day-heading"><abbr title={timezoneLabel(timezone)}>{clock.resolvedOptions().timeZone === 'UTC' ? 'UTC' : 'Local'}</abbr><br />All day</div>
          {#each visibleDays as day (day)}
            <div class="day-heading" role="group" aria-label={day} ondragover={pointer => pointer.preventDefault()} ondrop={pointer => drop(pointer, day)}>
              <button class:current={day === today} aria-label={dayLabel.format(midnight(day)) + ': New all-day event on ' + day} onclick={() => create(day, undefined, undefined, true)}>{dayLabel.format(midnight(day))}</button>
              {#each (eventsByDay.get(day) ?? []).filter(event => event.details.when.kind === 'allDay') as event, index (eventKey(event, index))}{@render eventButton(event)}{/each}
            </div>
          {/each}
          <div class="hours" aria-hidden="true">
            {#each hours as hour}<div>{clock.format(midnight(addDays(today, 1)).setHours(hour))}</div>{/each}
          </div>
          {#each visibleDays as day (day)}
            <div class="column" role="group" aria-label={dayLabel.format(midnight(day))}
              onpointerdown={(pointer) => startSelection(pointer, day)} onpointermove={moveSelection}
              onpointerup={endSelection} onpointercancel={() => selection = undefined}
              ondragover={pointer => pointer.preventDefault()} ondrop={pointer => drop(pointer, day, minuteAt(pointer, pointer.currentTarget))}>
              {#each Array(48) as _, index}
                <button class="slot" tabindex={index === 18 ? 0 : -1}
                  onkeydown={key => moveSlotFocus(key, index)} aria-label={'New event on ' + day + ' at ' + slot(day, index * 30).slice(11, 16)}
                  onclick={() => { if (!open) create(day, index * 30, index * 30 + 30) }}></button>
              {/each}
              {#if showTime && day === dateKey(now)}
                <div class="current-time" role="img" aria-label="Current time" style:top={(now.getHours() * 60 + now.getMinutes()) / 14.4 + '%'}></div>
              {/if}
              {#if selection?.day === day}
                <div class="selection" style:top={(Math.min(selection.start, selection.end) / 14.4) + '%'}
                  style:height={((Math.abs(selection.start - selection.end) + 30) / 14.4) + '%'}></div>
              {/if}
              {#each timedLayout(eventsByDay.get(day) ?? [], day) as { event, start, end, lane, lanes }, index (eventKey(event, index))}
                <div class="timed" style:top={start / 14.4 + '%'} style:height={(end - start) / 14.4 + '%'}
                  style:left={lane * 100 / lanes + '%'} style:width={100 / lanes + '%'}>
                  {@render eventButton(event)}
                  {#if event.editable !== false && dateKey(new Date(event.end!)) === day}
                    <button class="resize" aria-label={'Change duration of ' + event.details.title} draggable="true"
                      ondragstart={(pointer) => beginDrag(pointer, event, true)} ondragend={() => drag = undefined}
                      onclick={() => edit(event)}>↕</button>
                  {/if}
                </div>
              {/each}
            </div>
          {/each}
        </div>
      </div>
    {/if}
  </div>
</section>

{#if reminderMessages.length}
  <aside class="reminders" aria-label="Event reminders">
    {#each reminderMessages as reminder (reminder.key)}
      <div><span role="status">{reminder.title}</span><Button onclick={() => dismissReminder(reminder.key)}>Dismiss reminder</Button></div>
    {/each}
  </aside>
{/if}

<Dialog bind:open={calendarOptions} title="Browse calendars">
  {#if calendarOptions}{@render calendarNavigation()}{/if}
</Dialog>

{#if assistance}
  <SchedulingHelp {context} day={selected} {workingStart} {workingEnd} close={() => assistance = false}
    schedule={(day, start, end) => { assistance = false; selected = day; create(day, start, end); expanded = true }} />
{/if}
{#if invitationInbox}<Invitations {context} bind:open={invitationInbox} changed={() => revision++} />{/if}

{#if bookingOpen}
  <Resources {context} {booking} {selected} bind:open={bookingOpen} changed={day => {
    if (day) { selected = day; search = ''; hidden = hidden.filter(id => id !== '') }
    revision++
  }} />
{/if}
{#if subscriptionsOpen}<Subscriptions {context} bind:open={subscriptionsOpen} changed={() => {revision++; calendarRefresh++}} />{/if}
{#if importOpen}<ImportCalendar {context} {calendars} bind:open={importOpen} changed={() => revision++} />{/if}

<Dialog bind:open={exportOpen} title="Export calendar">
  <form class="editor" onsubmit={event => { event.preventDefault(); void downloadCalendar() }}>
    <label>Calendar
      <select bind:value={exportCalendar}>
        <option value="">Personal</option>
        {#each calendars.filter(calendar => ['owner', 'manager', 'editor', 'full'].includes(calendar.access)) as calendar (calendar.id)}
          <option value={calendar.id}>{calendar.name}</option>
        {/each}
      </select>
    </label>
    {#if exportError}<p role="alert">{exportError}</p>{/if}
    <Button type="submit" primary disabled={exportBusy}>Download ICS</Button>
  </form>
</Dialog>

<Dialog bind:open={preferences} title="Working hours">
  <form class="editor" onsubmit={event => { event.preventDefault(); void savePreferences() }}>
    {#if hoursLocked}<p>Your administrator has locked working hours. You can still change the current-time indicator.</p>{:else if inheritedHours}<p>Using inherited working hours.</p>{/if}
    {#if hoursSource}<p>Hours from {hoursSource === 'server' ? 'the server' : 'your organization'}.</p>{/if}
    <label>Working day starts <input disabled={hoursLocked} required type="time" bind:value={preferenceStart} /></label>
    <label>Working day ends <input disabled={hoursLocked} required type="time" bind:value={preferenceEnd} /></label>
    {#if preferenceStart >= preferenceEnd}<p role="alert">Working hours must end after they start.</p>{/if}
    <label class="checkbox"><input type="checkbox" bind:checked={preferenceIndicator} /> Show current-time indicator</label>
    <p>Administrators with diagnostic access can view these settings.</p>
    {#if preferenceError}<p role="alert">{preferenceError}</p>{/if}
    {#if !inheritedHours}
      <Button type="button" disabled={preferenceBusy} onclick={() => savePreferences(true)}>Use inherited hours</Button>
    {/if}
    <Button type="submit" primary disabled={preferenceBusy || preferenceStart >= preferenceEnd}>Save</Button>
  </form>
</Dialog>

{#if sharingCalendar && sharingOpen}
  <CalendarSharing {context} calendar={sharingCalendar} bind:open={sharingOpen} />
{/if}

{#if viewing}
  <Dialog bind:open={viewOpen} title={viewing.details.title}>
    <p>{displayTime(viewing)}</p>
    {#if viewing.details.location}<p>{viewing.details.location}</p>{/if}
    {#if viewing.details.description}<p>{viewing.details.description}</p>{/if}
  </Dialog>
{/if}

<Dialog bind:open={calendarEditor} title="New calendar" footer={calendarActions}>
  <form id={editorId + '-calendar'} class="editor" onsubmit={event => { event.preventDefault(); void saveCalendar() }}>
    {#if calendarError}<p role="alert" class="fp-status error" data-kind="error">{calendarError}</p>{/if}
    <label>Calendar name <input required maxlength="80" bind:value={calendarName} /></label>
    <label>Calendar color <input type="color" bind:value={calendarColor} /></label>
  </form>
</Dialog>

{#snippet calendarActions()}
  <div class="event-actions">
    <Button disabled={calendarSaving} onclick={() => calendarEditor = false}>Cancel</Button>
    <Button type="submit" form={editorId + '-calendar'} primary disabled={calendarSaving}>Save</Button>
  </div>
{/snippet}

{#snippet eventForm()}
  <form id={editorId} class="editor" onsubmit={submit => { submit.preventDefault(); void save() }}>
    {#if editorError}<p role="alert" class="fp-status error" data-kind="error">{editorError}</p>{/if}
    {#if editing?.occurrence}
        <label>Edit scope
          <select value={scope} onchange={event => chooseScope(event.currentTarget.value as Scope)}>
            <option value="occurrence">This occurrence</option>
            <option value="following">This and following occurrences</option>
            <option value="series">Entire series</option>
          </select>
        </label>
    {/if}
    <label>Title <input required maxlength="256" bind:value={draft.title} /></label>
    {#if calendars.length && !editing?.occurrence && (!editing?.details.calendarId || calendarNames.get(editing.details.calendarId)?.access === 'owner')}
      <label>Calendar
        <select aria-label="Event calendar" value={draft.calendarId ?? ''} onchange={change => {
          draft.calendarId = change.currentTarget.value || undefined
          if (draft.visibility?.kind === 'custom') draft.visibility = {kind:'default'}
        }}>
          <option value="">Personal</option>
          {#each calendars.filter(calendar => !calendar.readOnly && (calendar.access === 'owner' ||
              (!editing && (calendar.access === 'editor' || calendar.access === 'manager')))) as calendar (calendar.id)}
            <option value={calendar.id}>{calendar.name}</option>
          {/each}
        </select>
      </label>
    {/if}
    <label class="checkbox"><input type="checkbox" checked={draft.when.kind === 'allDay'} onchange={change => toggleAllDay(change.currentTarget.checked)} /> All day</label>
    <div class="date-fields">
      <label>Start <input required type={draft.when.kind === 'allDay' ? 'date' : 'datetime-local'} bind:value={draft.when.start} /></label>
      <label>{draft.when.kind === 'allDay' ? 'End (exclusive)' : 'End'} <input required type={draft.when.kind === 'allDay' ? 'date' : 'datetime-local'} bind:value={draft.when.end} /></label>
    </div>
    {#if expanded}
      {#if scope !== 'occurrence'}
        {#key scope}<RepeatEditor bind:repeat={draft.repeat} />{/key}
      {/if}
      {#if draft.when.kind === 'timed'}
        <TimezonePicker bind:zone={draft.when.timezone} />
        {#if isAmbiguous(draft.when.start, draft.when.timezone)}
          <label>Repeated start time <select aria-label="Repeated start time" bind:value={draft.when.startFold}><option value="earlier">First occurrence</option><option value="later">Second occurrence</option></select></label>
        {/if}
        {#if isAmbiguous(draft.when.end, draft.when.timezone)}
          <label>Repeated end time <select aria-label="Repeated end time" bind:value={draft.when.endFold}><option value="earlier">First occurrence</option><option value="later">Second occurrence</option></select></label>
        {/if}
      {/if}
      <div class="date-fields">
        <label>Availability <select value={draft.availability ?? 'busy'} onchange={change => draft.availability = change.currentTarget.value as Details['availability']}><option value="busy">Busy</option><option value="free">Free</option></select></label>
        <label>Status <select value={draft.status ?? 'confirmed'} onchange={change => draft.status = change.currentTarget.value as Details['status']}><option value="confirmed">Confirmed</option><option value="tentative">Tentative</option></select></label>
      </div>
      {#if !draft.calendarId || calendarNames.get(draft.calendarId)?.access === 'owner'}
        <label>Visibility
          <select value={draft.visibility?.kind ?? 'default'} onchange={change => {
            const kind = change.currentTarget.value
            draft.visibility = kind === 'custom' ? {kind, actors: []} : kind === 'private' ? {kind} : {kind:'default'}
          }}>
            <option value="default">Calendar default</option><option value="private">Private</option>
            {#if draft.calendarId}<option value="custom">Custom recipients</option>{/if}
          </select>
        </label>
        {#if draft.visibility?.kind === 'custom'}
          <label>Authorized account IDs <input required bind:value={customActors} placeholder="Comma-separated account IDs" /></label>
        {/if}
      {/if}
      <label>Location <input maxlength="512" bind:value={draft.location} /></label>
      <label>Description <textarea maxlength="8192" rows="4" bind:value={draft.description}></textarea></label>
      {#if !draft.calendarId || calendarNames.get(draft.calendarId)?.access === 'owner'}
        {#if scope !== 'occurrence'}
          {#key editorOpened}
            <AttendeeEditor bind:this={guests} {context} eventId={editing?.id} bind:attendees={draft.attendees} />
          {/key}
          {#if editing && (editing.seriesDetails ?? editing.details).attendees?.length}
            <MailScheduling {context} event={editing} />
          {/if}
        {:else if draft.attendees?.length}
          <p>Change attendees from the series or this and following occurrences.</p>
        {/if}
        <fieldset>
          <legend>Local reminders</legend>
          {#each [0, 5, 10, 15, 30, 60, 1440, 10080] as offset}
            <label class="checkbox">
              <input type="checkbox" checked={draft.reminders?.includes(offset)}
                disabled={(draft.reminders?.length ?? 0) >= 5 && !draft.reminders?.includes(offset)}
                onchange={event => {
                  draft.reminders = event.currentTarget.checked ? [...(draft.reminders ?? []), offset]
                    : (draft.reminders ?? []).filter(value => value !== offset)
                }} />
              {offset === 0 ? 'At start' : offset === 1440 ? '1 day before' : offset === 10080 ? '1 week before' : offset + ' minutes before'}
            </label>
          {/each}
        </fieldset>
      {/if}
    {:else}
      <Button onclick={() => expanded = true}>More options</Button>
    {/if}
  </form>
{/snippet}

{#snippet actions()}
  <div class="event-actions">
    {#if editing}<Button disabled={busy} onclick={() => confirm('Delete the event or series selection?') && save(true)}>Delete</Button>{/if}
    <Button disabled={busy} onclick={() => open = false}>Cancel</Button>
    <Button type="submit" form={editorId} primary disabled={busy}>Save</Button>
  </div>
{/snippet}

{#if open && !expanded}
  <div class="quick" role="dialog" tabindex="-1" popover="manual" bind:this={quick} aria-label="Quick event"
    onkeydown={key => { if (key.key === 'Escape') open = false }}>
    <h2>New event</h2>
    {@render eventForm()}
    {@render actions()}
  </div>
{/if}
{#if expanded}
  <Dialog bind:open title={editing ? 'Edit event' : 'New event'} footer={actions}>
    {@render eventForm()}
  </Dialog>
{/if}

<style>
  .calendar { display:grid; grid-template-columns:16rem minmax(0,1fr); min-height:75vh; background:var(--surface); }
  .calendar-sidebar { padding:1rem; background:var(--sidebar); border-inline-end:1px solid var(--divider); }
  .workspace { min-inline-size:0; }
  .workspace-header { padding:.5rem 1rem; border-bottom:1px solid var(--divider); }
  .workspace-header :global(.fp-toolbar) { flex-wrap:nowrap; gap:.45rem; padding:0; }
  .workspace-header h1 { flex:1; margin:0; font-size:clamp(1.1rem, 1.6vw, 1.45rem); line-height:1.25; }
  .workspace-header :global(.fp-menu > div) { position:absolute; inset-inline-end:0; z-index:5; min-inline-size:12rem; }
  .workspace-header :global(.fp-menu > div .fp-button),
  .calendar-navigation :global(.fp-button) { justify-content:flex-start; }
  .period-arrows, .search-row, .collection-heading, .mini-title { display:flex; align-items:center; gap:.25rem; }
  .search-row { margin-block-start:.5rem; }
  .search-row input { flex:1; min-inline-size:0; }
  .calendar-navigation { display:grid; gap:.15rem; margin-block:1rem; }
  .calendar-navigation :global(.fp-button) { gap:.55rem; }
  .count { margin-inline-start:auto; padding:.05rem .45rem; border-radius:1rem; background:var(--selected); }
  .calendar :global(.create-event) { inline-size:100%; gap:.5rem; }
  .mobile-create, .workspace-header :global(.sidebar-toggle) { display:none; }
  .mini-title { margin:1rem 0 .5rem; }
  .mini-title strong, .collection-heading h2 { margin-inline-end:auto; }
  .collection-heading h2 { font-size:1rem; margin-block:0; }
  .mini { display:grid; grid-template-columns:repeat(7,minmax(0,1fr)); text-align:center; gap:.15rem; }
  .mini span { color:var(--muted); }
  button { background:transparent; color:inherit; cursor:pointer; border:0; border-radius:var(--radius); }
  button:hover { background:var(--hover); }
  button[aria-pressed=true], .current { color:var(--on-accent); background:var(--accent); }
  .outside { color:var(--muted); background:var(--sidebar); }
  .month { display:grid; grid-template-columns:repeat(7,minmax(0,1fr)); }
  .weekday { text-align:center; padding:.4rem 0; }
  .month-day { min-height:6rem; padding:.22rem; border-top:1px solid var(--divider); border-right:1px solid var(--divider); overflow:hidden; }
  .month-day > button:first-child { margin-bottom:.2rem; }
  .scroll { overflow:auto; max-height:calc(100dvh - 12rem); min-height:16rem; }
  .current-time { position:absolute; inset-inline:0; height:2px; background:var(--danger, #c03548); z-index:2; pointer-events:none; }
  .reminders { position:fixed; inset:auto 1rem 1rem auto; z-index:8; padding:.6rem; background:var(--surface); border:1px solid var(--border); border-radius:.4rem; }
  .reminders div { display:flex; flex-wrap:wrap; align-items:center; gap:.5rem; }
  .schedule { display:grid; grid-template-columns:5rem repeat(var(--days), minmax(7rem,1fr)); }
  .day-heading { text-align:center; z-index:2; position:sticky; top:0; background:var(--surface); border-bottom:1px solid var(--divider); padding:.3rem; overflow-wrap:anywhere; }
  .hours { text-align:right; color:var(--muted); }
  .hours div { height:3rem; padding:0 .4rem; white-space:nowrap; }
  .column { position:relative; border-left:1px solid var(--divider); }
  .slot { height:1.5rem; width:100%; display:block; border-radius:0; border-bottom:1px solid var(--divider); }
  .slot:nth-child(odd) { border-bottom-style:dotted; }
  .selection { position:absolute; inset-inline:0; background:var(--selected); pointer-events:none; }
  .timed { position:absolute; padding-inline:.15rem; min-height:1rem; display:flex; overflow:hidden; }
  .resize { min-width:24px; padding:0 .25rem; background:var(--selected); border-radius:0; cursor:ns-resize; }
  .event { display:flex; flex-direction:column-reverse; justify-content:flex-end; text-align:left; margin:.1rem 0; width:100%; padding:.12rem .35rem; min-width:0; background:var(--selected); border-left:3px solid var(--event-color,var(--accent)); line-height:1.2; }
  .event.tentative { border-left-style:dashed; }
  .calendar-list { display:grid; gap:.35rem; margin-top:1.1rem; }
  .calendar-entry { display:flex; align-items:center; justify-content:space-between; gap:.3rem; }
  .calendar-list label { display:flex; align-items:center; gap:.35rem; overflow-wrap:anywhere; }
  .calendar-list input { min-height:auto; }
  .color { width:.65rem; height:.65rem; flex:none; border-radius:50%; }
  .event:hover { background:var(--hover); }
  .event span, .event strong { display:block; flex:none; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .event span { font-size:.8em; }
  .agenda, .loading, .error { padding:.5rem 1rem; }
  .agenda h3 { border-bottom:1px solid var(--divider); padding-bottom:.3rem; }
  .agenda .event { padding:.5rem; }
  .error { color:var(--danger); background:var(--danger-surface); }
  .quick { width:min(26rem, calc(100% - 2rem)); margin:auto; padding:1rem; background:var(--surface); color:var(--text); border:1px solid var(--divider); border-radius:var(--radius); box-shadow:0 .5rem 2rem #0003; }
  .quick h2 { margin:0 0 .65rem; }
  .event-actions { display:flex; justify-content:flex-end; flex-wrap:wrap; gap:.5rem; margin-top:.5rem; }
  .editor, .editor label { display:grid; gap:.3rem; }
  .editor { gap:.65rem; }
  .editor .checkbox { display:flex; align-items:center; }
  .date-fields { display:flex; flex-wrap:wrap; gap:.6rem; }
  textarea { font:inherit; color:var(--text); background:var(--surface); border:1px solid var(--line); border-radius:var(--radius); }
  @media(max-width: 820px) {
    .calendar { grid-template-columns:minmax(0,1fr); }
    .calendar-sidebar { display:none; }
    .workspace-header { padding:.45rem .6rem .55rem; }
    .workspace-header :global(.sidebar-toggle) { display:inline-flex; }
    .mobile-create { display:block; margin-block-start:.45rem; }
    .scroll { max-height:calc(100dvh - 15rem); }
  }
  @media(max-width: 480px) {
    .workspace-header :global(.fp-toolbar) { flex-wrap:wrap; gap:.2rem; }
    .workspace-header h1 { order:-1; flex-basis:100%; margin-block-end:.2rem; }
    .workspace-header select { margin-inline-start:auto; }
    .month-day { min-height:4rem; }
  }
</style>
