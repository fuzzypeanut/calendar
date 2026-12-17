<script lang="ts">
  import {onMount} from 'svelte'
  import Button from '../../design-system/src/Button.svelte'
  import Dialog from '../../design-system/src/Dialog.svelte'
  import Status from '../../design-system/src/Status.svelte'
  import type {Context} from './main'

  type Calendar = {id:string;name:string}
  type Device = {id:string;name:string;books:string[];createdAt:string}
  type Credential = {id:string;password:string}

  let {context,calendars}: {context:Context;calendars:Calendar[]}=$props()
  let enabled=$state(false)
  // PRD 0041: an installation whose identity provider is not fp_auth issues no device passwords.
  let unsupported=$state(false)
  let open=$state(false)
  let busy=$state(false)
  let error=$state('')
  let devices=$state<Device[]>([])
  let credential=$state<Credential>()
  let revoking=$state<Device>()
  let name=$state('')
  let selections=$state<string[]>([])
  let login=$state('')
  let password=$state('')
  let code=$state('')
  let url=$derived(window.location.origin+'/dav/caldav/')

  $effect(() => {
    if (!open) {
      credential=undefined
      password=''
      code=''
      revoking=undefined
    }
  })

  async function request<T>(path:string,body?:object):Promise<T> {
    const response=await fetch(path,{method:body?'POST':'GET',headers:body?{'Content-Type':'application/json'}:undefined,
      body:body?JSON.stringify(body):undefined,credentials:'same-origin',cache:'no-store',redirect:'error',signal:context.signal})
    if(!response.ok) throw new Error('Device request failed')
    return response.json()
  }

  async function work(operation:()=>Promise<void>,message:string) {
    if(busy)return
    busy=true
    error=''
    try {await operation()}
    catch {if(!context.signal.aborted)error=message}
    finally {busy=false}
  }

  async function load() {
    const result=await request<{items:Device[]}>('/api/v1/devices',{organization:context.organization,protocol:'caldav'})
    devices=result.items
  }
  async function issue() {
    const data={organization:context.organization,protocol:'caldav',name,books:selections,login,password,code}
    password=''
    code=''
    credential=await request<Credential>('/api/v1/auth/local/devices',data)
    name=''
    selections=[]
    await load()
  }
  async function revoke() {
    if(!revoking)return
    await request('/api/v1/devices',{organization:context.organization,protocol:'caldav',revoke:revoking.id})
    revoking=undefined
    await load()
  }
  function bookName(id:string) {
    return id==='personal'?'Personal':calendars.find(calendar=>calendar.id===id)?.name??'Previously selected calendar'
  }
  onMount(() => {
    void request<{caldav?:boolean;local?:boolean;deviceCredentials?:boolean}>('/api/v1/auth/methods')
      .then(methods=>{
        enabled=methods.caldav===true&&methods.local===true
        unsupported=methods.caldav===true&&methods.deviceCredentials===false
      }).catch(()=>{})
  })
</script>

{#if enabled}
  <Button variant="tertiary" onclick={() => {open=true; void work(load,'Connected devices could not be loaded.')}}>Connected devices</Button>
  <Dialog bind:open title="Connected devices">
    {#if error}<Status kind="error">{error}</Status>{/if}
    {#if credential}
      <Status kind="info">Save this application password now. It is shown once.</Status>
      <p>In your calendar app, add a CalDAV account and use these settings.</p>
      <dl class="fp-facts">
        <dt>Server URL</dt><dd>{url}</dd>
        <dt>Username</dt><dd><code>{credential.id}</code></dd>
        <dt>Application password</dt><dd><code>{credential.password}</code></dd>
      </dl>
      <Button onclick={() => credential=undefined}>Done</Button>
    {:else if revoking}
      <p>Revoke {revoking.name}? Its next sync will require a new credential. Your calendars will stay in Calendar.</p>
      <div class="fp-actions">
        <Button onclick={() => revoking=undefined} disabled={busy}>Cancel</Button>
        <Button primary onclick={() => void work(revoke,'This device could not be revoked.')} disabled={busy}>Revoke device</Button>
      </div>
    {:else}
      {#if devices.length}
        <ul class="devices">
          {#each devices as device (device.id)}
            <li><div><strong>{device.name}</strong><br><small>{device.books.map(bookName).join(', ')}</small></div>
              <Button onclick={() => revoking=device} disabled={busy}>Revoke</Button>
            </li>
          {/each}
        </ul>
      {/if}
      <h3>Connect a device</h3>
      <form class="fp-form" onsubmit={event => {event.preventDefault();void work(issue,'Check your sign-in details and selected calendars.')}}>
        <label>Device or app name <input bind:value={name} maxlength="100" required></label>
        <fieldset>
          <legend>Calendars to synchronize</legend>
          {#each [{id:'personal',name:'Personal'},...calendars] as book (book.id)}
            <label class="option"><input type="checkbox" value={book.id} bind:group={selections} disabled={selections.length>=32&&!selections.includes(book.id)}> {book.name}</label>
          {/each}
        </fieldset>
        <p class="fp-hint">Confirm with your current sign-in details.</p>
        <label>Sign-in name <input bind:value={login} autocomplete="username" required></label>
        <label>Password <input type="password" bind:value={password} autocomplete="current-password" required></label>
        <label>Verification code <input bind:value={code} inputmode="numeric" autocomplete="one-time-code" pattern={'[0-9]{6}'} required></label>
        <div><Button primary type="submit" disabled={busy||!selections.length}>Generate application password</Button></div>
      </form>
    {/if}
  </Dialog>
{:else if unsupported}
  <Status kind="info">Connected devices are unavailable: this installation's identity provider does not issue device passwords.</Status>
{/if}

<style>
  dd { overflow-wrap:anywhere; }
  .devices { padding:0; list-style:none; }
  .devices li { display:flex; justify-content:space-between; gap:1rem; align-items:center; padding:.55rem 0; border-bottom:1px solid var(--divider); }
  fieldset { min-width:0; border:1px solid var(--divider); border-radius:var(--radius); }
  form label.option { display:flex; align-items:center; gap:.45rem; }
</style>
