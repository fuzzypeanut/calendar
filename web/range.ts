import { addDays, days, midnight, type Omissions } from './dates'

type Request = <T>(path: string, options?: RequestInit) => Promise<T>
const tooLarge = ['ANSWER_TOO_LARGE', 'RANGE_TOO_DENSE']

/** Read the events from start to end (exclusive). A range that is too large for one answer is read in parts. Days that
 * are too large on their own are named in `missing`. */
export async function readEvents<T extends { id: string; occurrence?: string; details: { when: { start: string } } }>(
  request: Request, start: string, end: string, filter: string, signal: AbortSignal
): Promise<{ events: T[]; missing: string[] } & Omissions> {
  const query = new URLSearchParams({
    start: midnight(start).toISOString(), end: midnight(end).toISOString(), startDate: start, endDate: end, omitted: 'true'
  })
  if (filter) query.set('q', filter)
  try {
    const { items, omitted, moreOmitted } = await request<{ items: T[] } & Omissions>('/events?' + query, { signal })
    return { events: items, missing: [], omitted, moreOmitted }
  } catch (failure) {
    if (signal.aborted || !(failure instanceof Error) || !tooLarge.includes(failure.message)) throw failure
  }
  const count = Math.round((+midnight(end) - +midnight(start)) / 86400000)
  if (count <= 1) return { events: [], missing: days(start, 1), omitted: [], moreOmitted: false }
  const middle = addDays(start, Math.floor(count / 2))
  const first = await readEvents<T>(request, start, middle, filter, signal)
  const second = await readEvents<T>(request, middle, end, filter, signal)
  // An event that crosses the middle is in both parts. The answer names the occurrence of a series only to those who
  // see its details, so its own start tells the occurrences apart.
  const key = (event: T) => event.id + '/' + (event.occurrence ?? '') + '/' + event.details.when.start
  const known = new Set(first.events.map(key))
  return {
    events: [...first.events, ...second.events.filter(event => !known.has(key(event)))],
    missing: [...first.missing, ...second.missing],
    omitted: [...new Map([...first.omitted, ...second.omitted].map(item => [item.calendarId, item])).values()],
    moreOmitted: first.moreOmitted || second.moreOmitted
  }
}
