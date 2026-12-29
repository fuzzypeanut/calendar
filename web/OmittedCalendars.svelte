<script lang="ts">
  import type { Omissions } from './dates'

  let { omitted }: { omitted: Omissions } = $props()
  const names = (reason: string) => omitted.omitted.filter(item => item.reason === reason).map(item => item.name).join(', ')
  let dense = $derived(names('events'))
  let surplus = $derived(names('shares'))
</script>

{#if dense}<p role="status" class="fp-status omitted">
  Not shown, because these shared calendars have too many events for this date range: {dense}. Select a shorter range, or remove them from your calendars.
</p>{/if}
{#if surplus || omitted.moreOmitted}<p role="status" class="fp-status omitted">
  Only 100 shared calendars are shown at a time.{surplus ? ' Not shown: ' + surplus + '.' : ''}{omitted.moreOmitted ? ' There are more.' : ''} Remove shared calendars that you do not need.
</p>{/if}

<style>
  .omitted { overflow-wrap:anywhere; max-block-size:9rem; overflow-y:auto; }
</style>
