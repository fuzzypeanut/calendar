<script lang="ts">
  import { timezoneLabel } from './dates'
  let { zone = $bindable() }: { zone: string } = $props()
  const id = $props.id()
  const choices = [...new Set(['UTC', zone, ...Intl.supportedValuesOf('timeZone')])]
  const labels = new Map(choices.map(value => [timezoneLabel(value), value]))
  let input: HTMLInputElement

  function select(event: Event) {
    const element = event.currentTarget as HTMLInputElement
    const value = labels.get(element.value) ?? choices.find(zone => zone.toLowerCase() === element.value.toLowerCase())
    element.setCustomValidity(value ? '' : 'Select a timezone from the suggestions.')
    if (value) zone = value
  }

  $effect(() => {
    input.value = timezoneLabel(zone)
    input.setCustomValidity('')
  })
</script>

<label>Timezone <input required bind:this={input} list={id} oninput={select} autocomplete="off" /></label>
<datalist {id}>
  {#each choices as option (option)}
    <option value={timezoneLabel(option)} label={option}></option>
  {/each}
</datalist>

<style>
  label { display:grid; gap:.3rem; }
</style>
