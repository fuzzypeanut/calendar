export type Access = 'availability' | 'limited' | 'full' | 'editor' | 'manager' | 'owner'
export type Calendar = { id: string; name: string; color: string; access: Access; readOnly?: boolean; hidden?: boolean }
// Shared calendars that an answer leaves out: too many events in the range, or more shares than are read at a time.
export type Omissions = { omitted: { calendarId: string; name: string; reason: 'events' | 'shares' }[]; moreOmitted: boolean }
export type Visibility = { kind: 'default' } | { kind: 'private' } | { kind: 'custom'; actors: string[] }
export type View = 'day' | 'week' | 'month' | 'agenda'
export type Fold = 'earlier' | 'later'
export type Schedule =
  | { kind: 'allDay'; start: string; end: string }
  | { kind: 'timed'; start: string; end: string; timezone: string; startFold: Fold; endFold: Fold }
export type Weekday = 'MO' | 'TU' | 'WE' | 'TH' | 'FR' | 'SA' | 'SU'
export type Repeat = {
  frequency: 'daily' | 'weekly' | 'monthly' | 'yearly'
  interval: number
  weekdays?: Weekday[]
  monthMode?: 'date' | 'weekday'
  end: { kind: 'never' } | { kind: 'date'; date: string } | { kind: 'count'; count: number }
}
export type Details = { title: string; description: string; location: string; when: Schedule; repeat?: Repeat; calendarId?: string;
  availability?: 'busy' | 'free'; status?: 'confirmed' | 'tentative'; visibility?: Visibility;
  attendees?: Attendee[]; reminders?: number[] }
export type Attendee = { email: string; role: 'required' | 'optional'; accountId?: string }
export type ResourceSchedule = {
  start: string; end: string; timezone: string; startFold: Fold; endFold: Fold
  frequency: 'once' | 'daily' | 'weekly'; count: number
}
export type Reservation = {
  canReschedule: boolean; canCancel: boolean
  id: string; revision: number; resourceId: string; name: string; start: string; end: string; schedule: ResourceSchedule
}
export type Event = { booking?: Reservation; id: string; revision: number; start: string | null; end: string | null; details: Details; occurrence?: string; seriesDetails?: Details; editable?: boolean }

export const timezone = Intl.DateTimeFormat().resolvedOptions().timeZone
const dates = new Intl.DateTimeFormat('en-CA', { year: 'numeric', month: '2-digit', day: '2-digit' })
export const dateKey = (date: Date) => dates.format(date)
export const midnight = (key: string) => new Date(key + 'T00:00:00')
export const addDays = (key: string, amount: number) => {
  const date = midnight(key)
  date.setDate(date.getDate() + amount)
  return dateKey(date)
}
export const weekStart = (key: string) => addDays(key, -((midnight(key).getDay() + 6) % 7))
export const monthStart = (key: string) => key.slice(0, 7) + '-01'
export const days = (start: string, count: number) => Array.from({ length: count }, (_, i) => addDays(start, i))
export function moveMonth(key: string, amount: number) {
  const date = midnight(monthStart(key))
  date.setMonth(date.getMonth() + amount)
  return dateKey(date)
}

export function interval(key: string, view: View) {
  const start = view === 'month' ? weekStart(monthStart(key)) : view === 'week' ? weekStart(key) : key
  const count = { day: 1, week: 7, month: 42, agenda: 30 }[view]
  return { start, end: addDays(start, count), count }
}

export function slot(key: string, minutes: number) {
  const day = addDays(key, Math.floor(minutes / 1440))
  minutes = ((minutes % 1440) + 1440) % 1440
  const hour = String(Math.floor(minutes / 60)).padStart(2, '0')
  const minute = String(minutes % 60).padStart(2, '0')
  return day + 'T' + hour + ':' + minute + ':00'
}

export function overlaps(event: Event, day: string) {
  const end = addDays(day, 1)
  if (event.details.when.kind === 'allDay') {
    return event.details.when.start < end && event.details.when.end > day
  }
  return Date.parse(event.start!) < +midnight(end) && Date.parse(event.end!) > +midnight(day)
}

export function minutesOn(instant: string, day: string) {
  const date = new Date(instant)
  if (dateKey(date) < day) return 0
  if (dateKey(date) > day) return 1440
  return date.getHours() * 60 + date.getMinutes()
}

function localTimestamp(instant: number, zone: string) {
  const formatter = new Intl.DateTimeFormat('en-CA', {
    timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit',
    hour: '2-digit', minute: '2-digit', second: '2-digit', hourCycle: 'h23'
  })
  const parts = Object.fromEntries(formatter.formatToParts(instant).map(part => [part.type, part.value]))
  return parts.year + '-' + parts.month + '-' + parts.day + 'T' + parts.hour + ':' + parts.minute + ':' + parts.second
}

export function wallTime(instant: number, zone: string): [string, Fold] {
  const local = localTimestamp(instant, zone)
  const previous = instant - 86400000
  const previousOffset = Date.parse(localTimestamp(previous, zone) + 'Z') - previous
  const alternative = Date.parse(local + 'Z') - previousOffset
  return [local, alternative < instant && localTimestamp(alternative, zone) === local ? 'later' : 'earlier']
}

export function timezoneLabel(zone: string) {
  return zone.split('/').reverse().map(part => part.replaceAll('_', ' ')).join(' · ')
}

export function isAmbiguous(local: string, zone: string) {
  const normalized = local.length === 16 ? local + ':00' : local
  const civil = Date.parse(normalized + 'Z')
  if (!Number.isFinite(civil)) return false
  try {
    const offsets = new Set([-86400000, 86400000].map(delta => {
      const sample = civil + delta
      return Date.parse(localTimestamp(sample, zone) + 'Z') - sample
    }))
    return [...offsets].filter(offset => localTimestamp(civil - offset, zone) === normalized).length > 1
  } catch {
    return false
  }
}

export function timedLayout(events: Event[], day: string) {
  const items = events.filter(event => event.start && event.end).map(event => {
    const start = minutesOn(event.start!, day)
    return { event, start, end: Math.max(start + 15, minutesOn(event.end!, day)), lane: 0, lanes: 1 }
  }).sort((a, b) => a.start - b.start || b.end - a.end)
  const laneEnds: number[] = []
  let groupStart = 0
  let groupEnd = 0
  for (const [index, item] of items.entries()) {
    if (item.start >= groupEnd && laneEnds.length) {
      for (const previous of items.slice(groupStart, index)) previous.lanes = laneEnds.length
      laneEnds.length = 0
      groupStart = index
    }
    groupEnd = Math.max(groupEnd, item.end)
    const available = laneEnds.findIndex(end => end <= item.start)
    item.lane = available < 0 ? laneEnds.length : available
    laneEnds[item.lane] = item.end
  }
  for (const item of items.slice(groupStart)) item.lanes = laneEnds.length
  return items
}
