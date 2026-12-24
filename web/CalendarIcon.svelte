<script lang="ts">
  let {name}: {name: 'room' | 'plus' | 'previous' | 'next' | 'inbox' | 'meeting' | 'panel' | 'search' | 'settings'} = $props()
</script>

<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7"
  stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
  {#if name === 'plus'}<path d="M12 5v14M5 12h14" />
  {:else if name === 'previous'}<path d="m15 6-6 6 6 6" />
  {:else if name === 'next'}<path d="m9 6 6 6-6 6" />
  {:else if name === 'inbox'}<path d="M3 13l3-8h12l3 8v5a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1zM3 13h5l2 3h4l2-3h5" />
  {:else if name === 'room'}<path d="M3 21h18M5 21V4h14v17M5 4l10-2v19M12 12h.1" />
  {:else if name === 'meeting'}<rect x="3" y="5" width="18" height="16" rx="2" /><path d="M8 3v4m8-4v4M3 10h18m-12 6 2 2 4-4" />
  {:else if name === 'panel'}<rect x="3" y="4" width="18" height="16" rx="2" /><path d="M9 4v16m-3-11h.1m0 4h.1" />
  {:else if name === 'search'}<circle cx="10.5" cy="10.5" r="6" /><path d="m15 15 5 5" />
  {:else}<path d="M4 7h16M4 17h16" /><circle cx="9" cy="7" r="2.5" fill="var(--surface)" /><circle cx="15" cy="17" r="2.5" fill="var(--surface)" />{/if}
</svg>
