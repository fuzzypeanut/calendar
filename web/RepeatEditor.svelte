<script lang="ts">
  import type { Repeat, Weekday } from './dates'
  let { repeat = $bindable() }: { repeat?: Repeat } = $props()

  const days: [Weekday, string][] = [
    ['MO', 'Monday'], ['TU', 'Tuesday'], ['WE', 'Wednesday'], ['TH', 'Thursday'],
    ['FR', 'Friday'], ['SA', 'Saturday'], ['SU', 'Sunday']
  ]
  const weekdays: Weekday[] = days.slice(0, 5).map(([day]) => day)
  const choices = [
    ['none', 'Does not repeat'], ['daily', 'Daily'], ['otherDay', 'Every other day'],
    ['weekly', 'Weekly'], ['otherWeek', 'Every two weeks'], ['monthly', 'Monthly by date'],
    ['monthlyWeekday', 'Monthly by weekday occurrence'], ['yearly', 'Annually'],
    ['weekdays', 'Weekdays only'], ['custom', 'Custom']
  ] as const
  type Preset = typeof choices[number][0]

  function preset(rule: Repeat | undefined): Preset {
    if (!rule) return 'none'
    if (rule.frequency === 'weekly' && rule.interval === 1 && rule.weekdays?.join() === weekdays.join()) return 'weekdays'
    if (rule.weekdays?.length) return 'custom'
    if (rule.frequency === 'daily' && rule.interval === 2) return 'otherDay'
    if (rule.frequency === 'weekly' && rule.interval === 2) return 'otherWeek'
    if (rule.interval !== 1) return 'custom'
    if (rule.frequency === 'monthly' && rule.monthMode === 'weekday') return 'monthlyWeekday'
    return rule.frequency
  }

  let custom = $state(false)
  let selected = $derived(custom && repeat ? 'custom' : preset(repeat))

  function select(value: Preset) {
    custom = value === 'custom'
    const end = repeat?.end ?? { kind: 'never' as const }
    switch (value) {
      case 'none': repeat = undefined; break
      case 'otherDay': repeat = { frequency: 'daily', interval: 2, end }; break
      case 'otherWeek': repeat = { frequency: 'weekly', interval: 2, end }; break
      case 'monthlyWeekday': repeat = { frequency: 'monthly', interval: 1, monthMode: 'weekday', end }; break
      case 'weekdays': repeat = { frequency: 'weekly', interval: 1, weekdays, end }; break
      case 'custom': repeat ??= { frequency: 'weekly', interval: 1, end }; break
      default: repeat = { frequency: value, interval: 1, end }
    }
  }
</script>

<label>Repeat
  <select aria-label="Repeat" value={selected} onchange={event => select(event.currentTarget.value as Preset)}>
    {#each choices as [value, label] (value)}<option {value}>{label}</option>{/each}
  </select>
</label>
{#if repeat}
  {#if selected === 'custom'}
    <div class="repeat-fields">
      <label>Interval <input type="number" required min="1" max="366" bind:value={repeat.interval} /></label>
      <label>Frequency
        <select value={repeat.frequency} onchange={event => {
          if (repeat) repeat = { ...repeat, frequency: event.currentTarget.value as Repeat['frequency'], weekdays: [], monthMode: 'date' }
        }}>
          <option value="daily">Days</option><option value="weekly">Weeks</option>
          <option value="monthly">Months</option><option value="yearly">Years</option>
        </select>
      </label>
    </div>
    {#if repeat.frequency === 'weekly' || repeat.frequency === 'daily'}
      <fieldset>
        <legend>Repeat on</legend>
        {#each days as [day, label] (day)}
          <label><input type="checkbox" checked={repeat.weekdays?.includes(day) ?? false} onchange={event => {
            if (!repeat) return
            const existing = repeat.weekdays ?? []
            repeat.weekdays = event.currentTarget.checked ? [...existing, day] : existing.filter(value => value !== day)
          }} /> {label}</label>
        {/each}
      </fieldset>
    {:else if repeat.frequency === 'monthly'}
      <label>Repeat by
        <select bind:value={repeat.monthMode}><option value="date">Date</option><option value="weekday">Weekday occurrence</option></select>
      </label>
    {/if}
  {/if}
  <div class="repeat-fields">
    <label>Ends
      <select aria-label="Ends" value={repeat.end.kind} onchange={event => {
        if (!repeat) return
        const kind = event.currentTarget.value
        repeat.end = kind === 'date' ? { kind, date: '' } : kind === 'count' ? { kind, count: 10 } : { kind: 'never' }
      }}>
        <option value="never">Never</option><option value="date">On a date</option><option value="count">After a number of occurrences</option>
      </select>
    </label>
    {#if repeat.end.kind === 'date'}<label>Last date <input required type="date" bind:value={repeat.end.date} /></label>{/if}
    {#if repeat.end.kind === 'count'}<label>Occurrences <input required type="number" min="1" max="65535" bind:value={repeat.end.count} /></label>{/if}
  </div>
{/if}

<style>
  label { display:grid; gap:.3rem; }
  .repeat-fields { display:flex; flex-wrap:wrap; gap:.6rem; }
  fieldset { border:1px solid var(--divider); display:flex; flex-wrap:wrap; gap:.35rem .75rem; }
  fieldset label { display:flex; align-items:center; }
</style>
