<script lang="ts">
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import RecipientPicker, { type ShareRecipient } from '../../design-system/src/RecipientPicker.svelte'
  import type { Context } from './main'
  import type { Access, Calendar } from './dates'

  type Grant = { calendarId: string; granteeId?: string; groupId?: string; access: Access | null; displayName?: string; disambiguator?: string }
  type Permissions = { revision: number; grants: Grant[] }
  let { context, calendar, open = $bindable(true) }: {
    context: Context; calendar: Calendar; open?: boolean
  } = $props()

  const levels: [Access, string][] = [
    ['availability', 'Availability only'],
    ['limited', 'Limited event details'],
    ['full', 'Full permitted event details'],
    ['editor', 'Editor'],
    ['manager', 'Calendar manager']
  ]
  const form = $props.id()
  let permissions = $state<Permissions>()
  let recipient = $state<ShareRecipient>()
  let editing = $state<Grant>()
  let pickerKey = $state(0)
  let access = $state<Access>('availability')
  let busy = $state(false)
  let error = $state('')
  let pending: { body: string; key: string } | undefined

  async function load() {
    try {
      permissions = await context.request<Permissions>('/shares?calendarId=' + encodeURIComponent(calendar.id))
    } catch (failure) {
      error = failure instanceof Error ? failure.message : 'Sharing could not be loaded.'
    }
  }

  $effect(() => { void load() })

  function label(grant: Grant) {
    return [grant.displayName ?? (grant.groupId ? 'Unavailable group' : 'Unavailable person'), grant.disambiguator]
      .filter(Boolean).join(' · ')
  }

  function submit() {
    if (editing) {
      void change(editing.groupId ? 'group' : 'account', editing.groupId ?? editing.granteeId ?? '', access)
    } else if (recipient) {
      void change(recipient.kind, recipient.id, access)
    }
  }

  async function change(kind: 'account' | 'group', target: string, level: Access | null) {
    if (!permissions || busy) return
    busy = true
    error = ''
    const revision = permissions.revision
    const subject = kind === 'group' ? { groupId: target.trim() } : { granteeId: target.trim() }
    const body = JSON.stringify({ revision, grant: { calendarId: calendar.id, ...subject, access: level } })
    if (pending?.body !== body) pending = { body, key: crypto.randomUUID() }
    try {
      await context.request('/shares', { method: 'POST', headers: {
        'Content-Type': 'application/json', 'Idempotency-Key': pending.key, 'If-Match': '"' + revision + '"'
      }, body })
      pending = undefined
      recipient = undefined
      editing = undefined
      pickerKey += 1
      await load()
    } catch (failure) {
      error = failure instanceof Error ? failure.message : 'The sharing change failed.'
    } finally {
      busy = false
    }
  }
</script>

<Dialog bind:open title={'Share ' + calendar.name} footer={actions}>
  {#if error}<p role="alert">{error}</p>{/if}
  {#if permissions}
    {#if permissions.grants.length}
      <ul>
        {#each permissions.grants as grant (grant.groupId ? "group:" + grant.groupId : grant.granteeId)}
          <li>
            <span>{label(grant)} · {levels.find(([role]) => role === grant.access)?.[1]}</span>
            <Button disabled={busy || !grant.displayName} onclick={() => {
              editing = grant
              access = grant.access ?? 'availability'
            }}>Edit access</Button>
            <Button disabled={busy} onclick={() => change(grant.groupId ? 'group' : 'account', grant.groupId ?? grant.granteeId ?? '', null)}>Remove access</Button>
          </li>
        {/each}
      </ul>
    {/if}
    <form id={form} onsubmit={event => { event.preventDefault(); submit() }}>
      {#if editing}
        <p>Editing access for {label(editing)}</p>
        <Button disabled={busy} onclick={() => editing = undefined}>Choose another recipient</Button>
      {:else}
        {#key pickerKey}
          <RecipientPicker disabled={busy} search={(query,cursor,signal) => context.request('/shares/recipients',{
            method:'POST',headers:{'Content-Type':'application/json'},signal,
            body:JSON.stringify({calendarId:calendar.id,query,cursor}),
          })} onselect={value => recipient = value} />
        {/key}
      {/if}
      <label>Permission <select class="fp-input" bind:value={access}>{#each levels as [role, label] (role)}<option value={role}>{label}</option>{/each}</select></label>
    </form>
  {:else if !error}
    <p role="status">Loading permissions…</p>
  {/if}
</Dialog>

{#snippet actions()}
  <Button disabled={busy} onclick={() => open = false}>Close</Button>
  {#if permissions}<Button primary type="submit" {form} disabled={busy || (!editing && !recipient)}>Save access</Button>{/if}
{/snippet}

<style>
  form, label { display:grid; gap:.4rem; }
  ul { padding:0; list-style:none; }
  li { display:flex; flex-wrap:wrap; align-items:center; gap:.35rem; margin:.4rem 0; overflow-wrap:anywhere; }
</style>
