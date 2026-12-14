import assert from 'node:assert/strict'
import { createHmac, randomUUID } from 'node:crypto'
import { readFile, writeFile } from 'node:fs/promises'
import { chromium } from 'playwright-core'

const origin = process.env.CALENDAR_APP_ORIGIN
const admin = process.env.CALENDAR_ADMIN_ORIGIN
const organization = process.env.CALENDAR_ORGANIZATION
assert.ok(origin && admin && organization, 'Supply the isolated Calendar Shell origins and organization')
const route = '/api/v1/plugins/org.fuzzypeanut.calendar/events'
const query = '?start=2026-12-07T00:00:00Z&end=2026-12-14T00:00:00Z&startDate=2026-12-07&endDate=2026-12-14'
const app = '/apps/' + encodeURIComponent(organization) + '/org.fuzzypeanut.calendar'
const login = process.env.CALENDAR_FIXTURE_LOGIN ?? 'calendar-fixture-user'
const password = 'Calendar fixture ' + randomUUID()
const phase = process.argv[2]
const freshSession = ['create', 'sign-in-member'].includes(phase)
const sessionPath = ['sign-in-member', 'group-member', 'group-withdrawn'].includes(phase)
  ? '/state/member-session.json' : '/state/session.json'

function totp(input) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  const bits = input.toUpperCase().replace(/[^A-Z2-7]/g, '').split('').map(c => alphabet.indexOf(c).toString(2).padStart(5, '0')).join('')
  const secret = Buffer.from((bits.match(/.{8}/g) || []).map(value => parseInt(value, 2)))
  const time = Buffer.alloc(8)
  time.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000)))
  const hash = createHmac('sha1', secret).update(time).digest()
  const code = hash.readUInt32BE(hash[19] & 15) & 0x7fffffff
  return String(code % 1_000_000).padStart(6, '0')
}

const args = ['--no-sandbox']
if (process.env.CALENDAR_APP_ADDRESS) {
  args.push('--host-resolver-rules=MAP ' + new URL(origin).hostname + ' ' + process.env.CALENDAR_APP_ADDRESS)
}
const browser = await chromium.launch({ args })
try {
  const context = await browser.newContext({ignoreHTTPSErrors:true, timezoneId:'UTC',
    storageState: freshSession ? undefined : sessionPath})
  const page = await context.newPage()
  page.setDefaultTimeout(12000)
  async function createAndEdit() {
    await page.goto(origin + app)
    await page.getByRole('button',{name:'New event',exact:true}).click()
    await page.getByLabel('Title').fill('Signed Calendar fixture')
    await page.getByRole('button',{name:'Save',exact:true}).click()
    const event = page.getByRole('button',{name:/^Signed Calendar fixture,/})
    await event.waitFor()
    await event.click()
    await page.getByLabel('Title').fill('Edited signed Calendar fixture')
    await page.getByRole('button',{name:'Save',exact:true}).click()
    await page.getByRole('button',{name:/^Edited signed Calendar fixture,/}).waitFor()
  }
  if (phase === 'create') {
    const unauthenticated = await context.request.get(origin + route, {headers:{'X-FP-Organization':organization}})
    assert.equal(unauthenticated.status(), 401)
    await page.goto(admin)
    await page.getByRole('button',{name:'Use an enrollment invitation'}).click()
    await page.getByLabel('Invitation code',{exact:true}).fill((await readFile('/state/enrollment-invitation','utf8')).trim())
    await page.getByRole('button',{name:'Open invitation'}).click()
    await page.getByText('Enter the setup key manually',{exact:true}).click()
    const key = await page.getByLabel('Authenticator setup key').inputValue()
    const recovery = (await page.getByRole('list',{name:'Enrollment recovery codes'}).locator('code').first().innerText()).trim()
    await page.getByLabel('Choose a sign-in name').fill(login)
    await page.getByLabel('Choose a password').fill(password)
    if (Date.now() % 30000 > 28000) await new Promise(resolve => setTimeout(resolve, 2200))
    await page.getByLabel('Authenticator verification code').fill(totp(key))
    await page.getByRole('checkbox',{name:'I saved the recovery codes'}).check()
    await page.getByRole('button',{name:'Finish enrollment'}).click()
    await page.getByText('Enrollment complete.',{exact:false}).waitFor()
    const signedIn = await context.request.post(origin+'/api/v1/auth/local/recover',{
      headers:{Origin:origin},data:{login,password,code:recovery}
    })
    assert.equal(signedIn.status(), 200)
    await createAndEdit()
    await writeFile(sessionPath, JSON.stringify(await context.storageState()), {mode:0o600})
    console.log('PASS real enrollment and sign-in, protected Shell app, create and revision-protected update through Gateway')
  } else if (phase === 'sign-in-member') {
    const memberPassword = (await readFile('/state/member-password', 'utf8')).trim()
    const code = (await readFile('/state/member-recovery', 'utf8')).split('\n')[0]
    const signedIn = await context.request.post(origin + '/api/v1/auth/local/recover', {
      headers: { Origin: origin }, data: { login, password: memberPassword, code }
    })
    assert.equal(signedIn.status(), 200)
    await writeFile(sessionPath, JSON.stringify(await context.storageState()), { mode: 0o600 })
    console.log('PASS independent native sign-in for the sharing recipient')
  } else if (phase === 'isolated-organization') {
    const anonymous = await browser.newContext({ ignoreHTTPSErrors: true })
    const denied = await anonymous.request.get(origin + route + query, { headers: { 'X-FP-Organization': organization } })
    assert.equal(denied.status(), 401)
    await anonymous.close()
    const before = await context.request.get(origin + route + query, { headers: { 'X-FP-Organization': organization } })
    assert.equal(before.status(), 200)
    assert.deepEqual(await before.json(), [])
    await createAndEdit()
    console.log('PASS existing live Identity session in isolated organization, empty initial range and signed Calendar create/update')
  } else if (phase === 'increment-two') {
    const prefix = '/api/v1/plugins/org.fuzzypeanut.calendar'
    const headers = { 'X-FP-Organization': organization, Origin: origin }
    async function write(path, data, revision) {
      const response = await context.request.post(origin + prefix + path, {
        headers: { ...headers, 'Idempotency-Key': path === '/calendars' ? data.id : randomUUID(),
          ...(revision === undefined ? {} : { 'If-Match': '"' + revision + '"' }) }, data
      })
      assert.ok(response.ok(), await response.text())
      return response.json()
    }
    const calendarId = randomUUID()
    await write('/calendars', { id: calendarId, name: 'Signed group collaboration', color: '#23716c' })
    await page.goto(origin + app)
    await page.getByRole('button', { name: 'Share Signed group collaboration', exact: true }).click()
    await page.getByLabel('Share with').selectOption('group')
    await page.getByLabel('Group ID').fill('calendar-team')
    await page.getByLabel('Permission').selectOption('limited')
    await page.getByRole('button', { name: 'Save access', exact: true }).click()
    await page.getByText('Group calendar-team · Limited event details', { exact: true }).waitFor()
    const shares = await context.request.get(origin + prefix + '/shares?calendarId=' + calendarId, { headers })
    assert.equal(shares.status(), 200)
    assert.deepEqual((await shares.json()).grants, [{ calendarId, groupId: 'calendar-team', access: 'limited' }])
    const details = { title: 'Signed group recurrence', description: 'Restricted fixture notes',
      location: 'Restricted fixture location', calendarId,
      when: { kind: 'allDay', start: '2026-12-07', end: '2026-12-08' },
      repeat: { frequency: 'daily', interval: 2, end: { kind: 'count', count: 3 } } }
    const event = await write('/events', { operation: 'create', details })
    await write('/events', { operation: 'delete', id: event.id, revision: 1,
      scope: 'occurrence', occurrence: '2026-12-09' }, 1)
    const result = await context.request.get(origin + route + query + '&q=Signed+group+recurrence', { headers })
    assert.equal(result.status(), 200)
    assert.deepEqual((await result.json()).map(row => row.occurrence), ['2026-12-07', '2026-12-11'])
    console.log('PASS signed Gateway sharing, bounded recurrence expansion, exception and authorized search')
  } else if (phase === 'group-member' || phase === 'group-withdrawn') {
    const headers = { 'X-FP-Organization': organization }
    const response = await context.request.get(origin + route + query + '&q=Signed+group+recurrence', { headers })
    assert.equal(response.status(), 200)
    const events = await response.json()
    if (phase === 'group-member') {
      assert.deepEqual(events.map(row => row.details.when.start), ['2026-12-07', '2026-12-11'])
      assert.ok(events.every(row => row.details.title === 'Signed group recurrence'
        && row.details.description === '' && row.details.location === '' && row.occurrence === undefined))
    } else assert.deepEqual(events, [])
    console.log(phase === 'group-member' ? 'PASS signed group recipient sees the permitted occurrence details'
      : 'PASS membership withdrawal removes the signed group recipient’s access in the existing session')
  } else if (phase === 'collaboration') {
    const member = (await readFile('/state/member-actor', 'utf8')).trim()
    const recipient = await browser.newContext({
      ignoreHTTPSErrors: true, timezoneId: 'UTC', storageState: '/state/member-session.json'
    })
    const prefix = origin + '/api/v1/plugins/org.fuzzypeanut.calendar'
    const headers = { 'X-FP-Organization': organization }
    const invitations = async () => {
      const response = await recipient.request.get(prefix + '/invitations', { headers })
      assert.equal(response.status(), 200)
      return response.json()
    }
    const previous = new Set((await invitations()).map(item => item.eventId))
    const title = 'Signed invitation review ' + randomUUID().slice(0, 8)
    await page.goto(origin + app)
    await page.getByRole('button', { name: 'New event', exact: true }).click()
    await page.getByLabel('Title').fill(title)
    await page.getByRole('button', { name: 'More options' }).click()
    await page.getByLabel('Attendee email or name').fill('participant@example.test')
    await page.getByRole('button', { name: 'Add', exact: true }).click()
    await page.getByLabel('Organization account ID for participant@example.test').fill(member)
    await page.getByLabel('Visibility').selectOption('private')
    await page.getByLabel('5 minutes before', { exact: true }).check()
    await page.getByLabel('30 minutes before', { exact: true }).check()
    await page.getByRole('button', { name: 'Save', exact: true }).click()
    await page.getByRole('button', { name: new RegExp('^' + title + ',') }).waitFor()
    const inbox = await recipient.newPage()
    await inbox.goto(origin + app)
    await inbox.getByRole('button', { name: 'Invitations', exact: true }).click()
    const items = await invitations()
    const position = items.findIndex(item => !previous.has(item.eventId))
    assert.ok(position >= 0)
    const event = items[position]
    const invitation = inbox.getByRole('dialog', { name: 'Invitations' }).locator('section').nth(position)
    await invitation.getByRole('heading', { name: 'Private event', exact: true }).waitFor()
    assert.equal(await inbox.getByText(title, { exact: true }).count(), 0)
    await invitation.getByRole('button', { name: 'Accept', exact: true }).click()
    await invitation.getByText(/required · Accepted/).waitFor()
    const roster = await context.request.get(prefix + '/invitations?eventId=' + event.eventId, { headers })
    assert.equal(roster.status(), 200)
    assert.deepEqual(await roster.json(), { responses: { [member]: 'accepted' }, emailDelivery: 'unavailable' })
    await recipient.close()
    console.log('PASS signed Calendar organizer UI, private inbox, recipient RSVP and unavailable email delivery')
  } else if (phase === 'measure') {
    const headers = { 'X-FP-Organization': organization, Origin: origin }
    const baseline = await context.request.get(origin + route + query, { headers })
    assert.equal(baseline.status(), 200)
    const events = await baseline.json()
    assert.ok(events.length >= 300, 'Seed the isolated performance fixture')
    const expected = JSON.stringify(events)
    const until = performance.now() + 30_000
    const read = async () => {
      const times = []
      while (performance.now() < until) {
        const start = performance.now()
        const response = await context.request.get(origin + route + query, { headers })
        assert.equal(response.status(), 200)
        assert.equal(JSON.stringify(await response.json()), expected)
        await response.dispose()
        times.push(performance.now() - start)
      }
      return times
    }
    const write = async () => {
      let count = 0
      while (performance.now() < until) {
        const create = await context.request.post(origin + route, { headers: { ...headers, 'Idempotency-Key': randomUUID() },
          data: { operation:'create', details:{ title:'Benchmark event', description:'', location:'',
            when:{kind:'allDay', start:'2027-01-01', end:'2027-01-02'} } } })
        assert.equal(create.status(), 200)
        const { id, revision } = await create.json()
        await create.dispose()
        const remove = await context.request.post(origin + route, { headers: { ...headers,
          'Idempotency-Key': randomUUID(), 'If-Match': '"' + revision + '"' }, data:{operation:'delete', id, revision} })
        assert.equal(remove.status(), 200)
        await remove.dispose()
        count += 2
        await new Promise(resolve => setTimeout(resolve, 500))
      }
      return count
    }
    const [samples, writes] = await Promise.all([Promise.all(Array.from({ length: 8 }, read)), write()])
    const times = samples.flat().sort((a,b) => a-b)
    const percentile = p => times[Math.floor((times.length - 1) * p)].toFixed(1)
    console.log(`MEASURE signed Shell HTTPS: ${times.length} reads, ${writes} writes, ${events.length} matching events, 30 seconds, eight readers and one writer, p50/p95/p99 ${percentile(.50)}/${percentile(.95)}/${percentile(.99)} ms, zero errors or mismatched reads`)
  } else if (phase === 'persisted') {
    await page.goto(origin + app)
    await page.getByRole('button',{name:/^Edited signed Calendar fixture,/}).waitFor()
    await page.reload()
    await page.getByRole('button',{name:/^Edited signed Calendar fixture,/}).waitFor()
    console.log('PASS signed Calendar data visible after workload restart and Shell reload')
  } else throw new Error('Unknown Calendar qualification phase')
} finally {
  await browser.close()
}
