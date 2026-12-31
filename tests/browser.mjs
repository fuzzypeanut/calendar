import { createServer } from 'node:http'
import { readFile } from 'node:fs/promises'
import assert from 'node:assert/strict'
import { chromium } from 'playwright-core'

// Exercise the built mount module with a test-only Shell request fixture.
// This test does not cover Authorization, database persistence or admission.
const module = await readFile(new URL('./main.js', import.meta.url))
const styles = new Map(await Promise.all(['tokens.css', 'workspace.css', 'public.css'].map(async filename => [
  '/' + filename, await readFile(new URL('./' + filename, import.meta.url))
])))
const mailAccount = 'd2917873-209e-4fd6-8ddc-68dee5cb37e8'
const mailOperation = '9848997e-67a1-46d3-92dd-e04b73a14361'
const receivedUid = 'received@example.test'
const receivedMessage = 'b7ea5d1f-70cd-44a8-8396-81a7f679b7dd'
const receivedIcs = ['BEGIN:VCALENDAR','VERSION:2.0','BEGIN:VEVENT','UID:'+receivedUid,
  'SUMMARY:Received fixture','DTSTART;VALUE=DATE:20261208','DTEND;VALUE=DATE:20261209','END:VEVENT','END:VCALENDAR',''].join('\r\n')
const responses = []
const retries = []
const exported = []
const server = createServer(async (request, response) => {
  if (request.url?.startsWith('/api/v1/plugins/org.fuzzypeanut.mail/scheduling/')) {
    const path = request.url.split('/scheduling/')[1]
    const payload = path === 'senders' ? {items:[{accountId:mailAccount,address:'organizer@example.test',displayName:'Organizer'}]}
      : {submission:{status:path.startsWith('message/resubmit')?'queued':'unknown',errorCode:null}}
    if (path.startsWith('message/resubmit')) {
      const chunks = []
      for await (const chunk of request) chunks.push(chunk)
      retries.push(JSON.parse(Buffer.concat(chunks).toString()))
    }
    response.writeHead(200, {'Content-Type':'application/json'}).end(JSON.stringify(payload))
    return
  }
  if (request.url?.startsWith('/api/v1/plugins/org.fuzzypeanut.mail/')) {
    const path = new URL(request.url,'http://fixture').pathname.split('org.fuzzypeanut.mail')[1]
    const payload = path === '/messages' ? {items:[{id:receivedMessage,subject:'Received fixture'}]}
      : path === '/message' ? {body:{invitation:{method:'REQUEST',uid:receivedUid,summary:'Received fixture',
          organizer:'other@example.test',attendees:[{address:'organizer@example.test'}]}},
          allAttachments:[{index:0,content_type:'text/calendar',size:receivedIcs.length}]}
      : path === '/attachment' ? {data:Buffer.from(receivedIcs).toString('base64'),size:receivedIcs.length,contentType:'text/calendar',done:true}
      : {submission:'fixture-queued',response:'ACCEPTED'}
    if (path === '/invitation/respond') {
      const chunks = []
      for await (const chunk of request) chunks.push(chunk)
      responses.push(JSON.parse(Buffer.concat(chunks).toString()))
    }
    response.writeHead(path === '/invitation/respond' ? 202 : 200,{'Content-Type':'application/json'}).end(JSON.stringify(payload))
    return
  }
  if (request.url?.startsWith('/api/v1/plugins/org.fuzzypeanut.contacts/suggestions?')) {
    assert.equal(request.headers['x-fp-organization'], 'test')
    response.writeHead(200, {'Content-Type':'application/json'}).end(JSON.stringify({
      items:[{name:'Frank Fixture',email:'frank@example.test'}]
    }))
    return
  }
  if (request.url?.startsWith('/api/v1/plugins/org.fuzzypeanut.calendar/export?')) {
    const query = new URL(request.url, 'http://fixture').searchParams
    assert.equal(query.get('parts'), 'true')
    exported.push(query.get('after'))
    response.writeHead(200, {'Content-Type':'text/calendar; charset=utf-8'}).end('BEGIN:VCALENDAR\r\nVERSION:2.0\r\n'
      + (query.get('after') ? '' : 'X-FUZZYPEANUT-NEXT:' + mailOperation + '\r\n') + 'END:VCALENDAR\r\n')
    return
  }
  if (request.url === '/main.js') {
    response.writeHead(200, { 'Content-Type': 'text/javascript' }).end(module)
    return
  }
  if (styles.has(request.url)) {
    response.writeHead(200, { 'Content-Type': 'text/css' }).end(styles.get(request.url))
    return
  }
  response.writeHead(200, { 'Content-Type': 'text/html' }).end(`
    <link rel="stylesheet" href="/tokens.css">
    <main></main><script type="module">
      import { mount } from '/main.js'
      const entries = new Map()
      const calendars = new Map()
      const resources = new Map()
      const reservations = new Map()
      window.resourceManager = true
      window.bookingWrites = []
      let lastWrite
      const controller = new AbortController()
      const subscribers = new Set()
      let bindings = {}
      function setBinding(id, enabled) {
        if (enabled) bindings[id] = '1.0.0'
        else delete bindings[id]
        for (const listener of subscribers) listener({...bindings})
      }
      window.setContactsBinding = enabled => setBinding('org.fuzzypeanut.contacts.lookup', enabled)
      window.setMailBinding = () => setBinding('org.fuzzypeanut.mail.scheduling', true)
      await mount(document.querySelector('main'), {
        organization: 'test', signal: controller.signal, user: window.fixtureUser,
        subscribeOptionalCapabilities(listener) {
          subscribers.add(listener)
          listener({...bindings})
          return () => subscribers.delete(listener)
        },
        async request(path, options) {
          if (path === '/resources') return [...resources.values()].filter(item => item.open)
          if (path === '/admin/resources' && !window.resourceManager) throw Error('ACCESS_DENIED')
          if (path === '/admin/resources' && !options?.method) return [...resources.values()]
          if (path.startsWith('/resources/availability?')) return []
          if (path.startsWith('/bookings?')) return [...reservations.values()]
          if (path === '/shares/hidden') {
            const {calendarId, hidden} = JSON.parse(options.body)
            const {hidden: _, ...calendar} = calendars.get(calendarId)
            calendars.set(calendarId, hidden ? {...calendar, hidden} : calendar)
            window.omittedCalendars = (window.omittedCalendars ?? []).filter(item => item.calendarId !== calendarId)
            return {calendarId, hidden}
          }
          if (path === '/calendars') {
            if (!options?.method) return [...calendars.values()]
            const calendar = JSON.parse(options.body)
            calendars.set(calendar.id, {...calendar, access:'owner'})
            return calendar
          }
          if (path === '/preferences') {
            if (options?.method === 'POST') {
              window.preferenceWrites = [...window.preferenceWrites ?? [], JSON.parse(options.body)]
              const {start, end, showTime, inherit, indicatorOnly} = JSON.parse(options.body)
              window.schedulingPreferences = indicatorOnly ? {...window.schedulingPreferences,showTime}
                : inherit ? {start:480,end:540,showTime,inherited:true,locked:true,source:'organization'} : {start, end, showTime}
            }
            return window.schedulingPreferences ?? null
          }
          if (path === '/import/preview') {
            if (JSON.parse(options.body).ics.includes('DENIED')) throw Error('Access denied')
            return {items:[{uid:'${receivedUid}',title:'Received fixture',date:'2026-12-08',exceptions:0,existing:null}]}
          }
          if (path === '/import') {
            window.importedInvitation = JSON.parse(options.body)
            return {applied:1}
          }
          const omissions = {omitted: window.omittedCalendars ?? [], moreOmitted: false}
          if (path.startsWith('/availability?')) return {items: [], ...omissions}
          if (path === '/invitations') return (window.invitations ?? []).slice(0, 100)
          if (path.startsWith('/invitations?after=')) {
            const after = decodeURIComponent(path.split('=')[1]).split('/')[1]
            return window.invitations.slice(window.invitations.findIndex(item => item.eventId === after) + 1)
          }
          if (path.startsWith('/invitations?')) return {responses:{},emailDelivery:'unavailable'}
          if (path.startsWith('/mail-scheduling?')) return {
            operations:[{operationId:'${mailOperation}',accountId:'${mailAccount}',method:'REQUEST',recipients:['someone@example.test'],
              calendar:'VCALENDAR\\r\\nSEQUENCE:1\\r\\nEND:VCALENDAR'}],
            organizer:{accountId:'${mailAccount}',cancelled:false},responses:[]
          }
          if (path.startsWith('/events?') && window.crowdedDay) {
            const query = new URLSearchParams(path.slice(8))
            const first = query.get('startDate'), last = query.get('endDate')
            const length = (Date.parse(last) - Date.parse(first)) / 86400000
            if (length > 3 || (first <= window.crowdedDay && last > window.crowdedDay)) throw Error('ANSWER_TOO_LARGE')
            // An all-day series of which only the busy times are shared: every occurrence has the same id and no start.
            const busy = Array.from({length:15}, (_, index) => {
              const day = offset => new Date(Date.parse(window.crowdedDay) + (index - 7 + offset) * 86400000).toISOString().slice(0, 10)
              return {id:'limited-series', revision:1, start:null, end:null, editable:false,
                details:{title:'Limited holiday', description:'', location:'', when:{kind:'allDay', start:day(0), end:day(1)}}}
            })
            return {omitted:[], moreOmitted:false, items: [...entries.values(), ...busy].filter(event => {
              const day = event.details.when.start.slice(0, 10)
              return day >= first && day < last
            })}
          }
          if (path.includes('omitted=true')) return {items: [...entries.values()], ...omissions}
          if (!options?.method) return [...entries.values()]
          if (!options.headers['Idempotency-Key']) throw Error('Missing request ID')
          const change = JSON.parse(options.body)
          lastWrite = change
          if (change.revision && options.headers['If-Match'] !== '"' + change.revision + '"') throw Error('Missing revision precondition')
          const id = change.id || crypto.randomUUID()
          const revision = (change.revision || 0) + 1
          if (path === '/admin/resources') {
            resources.set(id, {...change.resource, id, revision})
            return {id, revision}
          }
          if (path === '/bookings') {
            window.bookingWrites.push({change, key:options.headers['Idempotency-Key']})
            if (window.bookingWrites.length === 1) throw Error('RESOURCE_BUSY')
            if (window.bookingWrites.length === 2) throw Error('OPERATION_OUTCOME_UNKNOWN')
            if (change.operation === 'cancel') reservations.delete(id)
            else {
              const {schedule, resourceId, resourceRevision} = change
              const resource = resources.get(resourceId)
              if (resourceRevision !== resource.revision) throw Error('STALE_RESERVATION')
              reservations.set(id, {id, revision, schedule, resourceId, name:resource.name, canReschedule:true, canCancel:true,
                start:schedule.start + 'Z', end:schedule.end + 'Z'})
            }
            return {id, revision}
          }
          if (change.operation === 'delete') entries.delete(id)
          else {
            const when = change.details.when
            const timed = when.kind === 'timed'
            entries.set(id, {id, revision, details: change.details,
              start: timed ? when.start + 'Z' : null, end: timed ? when.end + 'Z' : null})
          }
          return {id, revision}
        }
      })
      window.readLastWrite = () => lastWrite
      window.receiveCalendar = calendar => calendars.set(calendar.id, calendar)
    </script>`)
})
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
const browser = await chromium.launch({ args: ['--no-sandbox'] })
try {
  const page = await browser.newPage({ timezoneId: 'UTC', viewport: { width: 1280, height: 900 } })
  page.setDefaultTimeout(8000)
  const failures = []
  page.on('pageerror', error => failures.push(error.message))
  await page.clock.install()
  await page.goto('http://127.0.0.1:' + server.address().port)
  await page.getByLabel('Calendar settings',{exact:true}).press('Enter')
  await page.getByRole('button',{name:'Import calendar',exact:true}).click()
  const importDialog = page.getByRole('dialog',{name:'Import calendar'})
  const reviewFile = async (headers, file=receivedIcs) => {
    const data = file.replace('VERSION:2.0', ['VERSION:2.0', ...headers].join('\r\n'))
    await importDialog.getByLabel('ICS file').setInputFiles({name:'export.ics', mimeType:'text/calendar', buffer:Buffer.from(data)})
    await importDialog.getByRole('button',{name:'Preview import'}).click()
  }
  await reviewFile(['PRODID:-//Google Inc//Google Calendar 70.9054//EN','X-WR-CALNAME:Team',' A',
    'ATTACH:https://example.invalid/private','BEGIN:VALARM','END:VALARM'])
  await importDialog.getByRole('status').filter({hasText:/Google Calendar/}).waitFor()
  assert.match(await importDialog.getByRole('status').textContent(), /TeamA/)
  const warnings = importDialog.getByRole('list', {name:'Fields to review'})
  assert.deepEqual(await warnings.getByRole('listitem').allTextContents(), ['Reminders','Attachments'])
  assert.equal(await importDialog.getByText(/example.invalid/).count(), 0)
  const timeNotice = importDialog.getByText(/Windows timezone names use the default IANA zone/)
  assert.equal(await timeNotice.count(), 0)
  const outlook = receivedIcs.replace('DTSTART;VALUE=DATE:20261208', 'DTSTART;TZID="Eastern Standard Time":20261208T090000')
    .replace('DTEND;VALUE=DATE:20261209', 'DTEND;TZID=Eastern Standard Time:20261208T100000')
  await reviewFile(['PRODID:-//Google Inc//Google Calendar 70.9054//EN'], outlook.replaceAll('Eastern Standard Time', 'America/New_York'))
  await importDialog.getByRole('status').filter({hasText:/Google Calendar/}).waitFor()
  assert.equal(await timeNotice.count(), 0)
  await reviewFile(['PRODID:-//Microsoft Corporation//Outlook 16.0 MIMEDIR//EN','X-MICROSOFT-CDO-BUSYSTATUS:BUSY',
    'X-WR-CALNAME;VALUE=TEXT;X-LABEL="room:1":Team\\, East\\; Q1:\\nA\\\\B'], outlook)
  await importDialog.getByText(/Outlook Calendar/).waitFor()
  await timeNotice.waitFor()
  assert.equal(await importDialog.locator('bdi').textContent(), 'Team, East; Q1: A\\B')
  assert.deepEqual(await warnings.getByRole('listitem').allTextContents(), ['Provider-specific fields'])
  await importDialog.getByLabel('ICS file').setInputFiles({name:'broken.ics', mimeType:'text/calendar', buffer:Buffer.from([0xff])})
  await importDialog.getByRole('button',{name:'Preview import'}).click()
  await importDialog.getByText(/encoded as UTF-8/).waitFor()
  assert.equal(await warnings.count(),0)
  await reviewFile(['X-WR-CALNAME:DENIED'], outlook)
  await importDialog.getByText('Access denied').waitFor()
  assert.equal(await timeNotice.count(), 0)
  assert.equal(await importDialog.getByRole('status').count(),0)
  assert.equal(await warnings.count(),0)
  assert.equal(await page.evaluate(() => window.importedInvitation), undefined)
  await page.keyboard.press('Escape')
  await importDialog.waitFor({state:'hidden'})
  await page.getByLabel('Calendar settings',{exact:true}).press('Escape')
  await page.getByRole('button', { name: 'New event', exact: true }).click()
  await page.getByLabel('Title').fill('Household meeting')
  await page.getByRole('button', { name: 'More options' }).click()
  await page.getByLabel('Location').fill('Library')
  await page.getByLabel('Description').fill('Bring the agenda')
  await page.getByLabel('Attendee email or name').fill('manual@example.test')
  await page.getByLabel('Attendee role').selectOption('optional')
  await page.getByRole('button', { name: 'Add', exact: true }).click()
  await page.evaluate(() => window.setContactsBinding(true))
  await page.getByLabel('Attendee email or name').fill('Frank')
  const suggestion = page.getByRole('button', { name: 'Frank Fixture · frank@example.test' })
  await suggestion.waitFor()
  await page.evaluate(() => window.setContactsBinding(false))
  await suggestion.waitFor({state:'hidden'})
  await page.evaluate(() => window.setContactsBinding(true))
  await page.getByLabel('Attendee role').selectOption('required')
  await suggestion.click()
  const attendeeAccount = '46de3c9a-04d8-41ce-a54e-dde67e4dcbac'
  await page.getByLabel('Organization account ID for frank@example.test').fill(attendeeAccount)
  await page.getByLabel('5 minutes before', {exact:true}).check()
  await page.getByLabel('30 minutes before', {exact:true}).check()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  const collaborative = await page.evaluate(() => window.readLastWrite())
  assert.deepEqual(collaborative.details.attendees, [
    {email:'manual@example.test',role:'optional'}, {email:'frank@example.test',role:'required',accountId:attendeeAccount}
  ])
  assert.deepEqual(collaborative.details.reminders,[5,30])
  await page.getByLabel('Calendar settings',{exact:true}).press('Enter')
  await page.getByRole('button', { name: 'Working hours', exact: true }).click()
  await page.getByLabel('Working day starts').fill('10:00')
  await page.getByLabel('Working day ends').fill('11:00')
  await page.getByLabel('Show current-time indicator').uncheck()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await page.getByRole('dialog', {name:'Working hours'}).waitFor({state:'hidden'})
  assert.deepEqual(await page.evaluate(() => window.schedulingPreferences), {start:600,end:660,showTime:false})
  await page.getByRole('button', { name: 'Find a meeting time', exact: true }).click()
  const assistance = page.getByRole('dialog', {name:'Scheduling assistance'})
  await assistance.getByRole('button', {name:'10:00', exact:true}).click()
  assert.match(await page.getByLabel('Start', {exact:true}).inputValue(), /T10:00/)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.getByRole('button', { name: 'Working hours', exact: true }).click()
  await page.getByRole('button', { name: 'Use inherited hours' }).click()
  await page.getByRole('dialog', {name:'Working hours'}).waitFor({state:'hidden'})
  assert.deepEqual(await page.evaluate(() => window.schedulingPreferences), {start:480,end:540,showTime:false,inherited:true,locked:true,source:'organization'})
  await page.getByRole('button', { name: 'Find a meeting time', exact: true }).click()
  await assistance.getByRole('button', {name:'08:00', exact:true}).click()
  assert.match(await page.getByLabel('Start', {exact:true}).inputValue(), /T08:00/)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.getByRole('button', { name: 'Working hours', exact: true }).click()
  await page.getByText('Your administrator has locked working hours.', {exact:false}).waitFor()
  await page.getByText('Hours from your organization.').waitFor()
  await page.getByText('Administrators with diagnostic access can view these settings.').waitFor()
  assert.ok(await page.getByLabel('Working day starts').isDisabled())
  assert.ok(await page.getByLabel('Working day ends').isDisabled())
  assert.equal(await page.getByRole('button', {name:'Use inherited hours'}).count(), 0)
  await page.getByLabel('Show current-time indicator').check()
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await page.getByRole('dialog', {name:'Working hours'}).waitFor({state:'hidden'})
  assert.deepEqual(await page.evaluate(() => window.schedulingPreferences), {start:480,end:540,showTime:true,inherited:true,locked:true,source:'organization'})
  await page.getByRole('button', { name: 'Invitations', exact: true }).click()
  await page.getByText('No invitations.', {exact:true}).waitFor()
  await page.evaluate(() => window.setMailBinding())
  await page.getByRole('button',{name:'Check Mail Inbox',exact:true}).click()
  await page.getByRole('heading',{name:'Received fixture',exact:true}).waitFor()
  await page.getByRole('button',{name:'Accept',exact:true}).click()
  await page.getByText('Mail queued your response. Check Mail for delivery status.',{exact:true}).waitFor()
  assert.deepEqual(responses,[{message:receivedMessage,response:'accept'}])
  await page.getByRole('button',{name:'Add to Calendar',exact:true}).click()
  await page.getByText('The invitation was added to your personal calendar.',{exact:true}).waitFor()
  assert.deepEqual(await page.evaluate(() => window.importedInvitation),
    {ics:receivedIcs,decisions:{[receivedUid]:{action:'create'}}})
  await page.keyboard.press('Escape')
  const event = page.getByRole('button', { name: /^Household meeting,/ })
  await event.waitFor()
  for (const view of ['day', 'month', 'agenda', 'week']) {
    await page.getByLabel('View', { exact: true }).selectOption(view)
    await event.waitFor()
  }
  await event.press('Enter')
  assert.equal(await page.getByLabel('Location').inputValue(), 'Library')
  await page.evaluate(() => window.setMailBinding())
  await page.getByRole('button',{name:'Check Mail accounts and delivery'}).click()
  await page.getByText(/Possibly sent/).waitFor()
  page.once('dialog', dialogue => dialogue.dismiss())
  await page.getByRole('button',{name:'Resubmit',exact:true}).click()
  assert.deepEqual(retries, [])
  const queued = page.waitForResponse(response => response.url().includes('/scheduling/message/resubmit?'))
  page.once('dialog', dialogue => dialogue.accept())
  await page.getByRole('button',{name:'Resubmit',exact:true}).click()
  assert.equal((await queued).status(), 200)
  assert.deepEqual(retries, [{confirmPossibleDuplicate:true}])
  await page.getByLabel('Title').fill('Budget review')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  await page.getByRole('button', { name: /^Budget review,/ }).waitFor()
  await page.getByLabel('View', { exact: true }).selectOption('day')
  const first = page.getByRole('button', { name: /New event on .* at 10:00/ })
  const last = page.getByRole('button', { name: /New event on .* at 11:00/ })
  await first.scrollIntoViewIfNeeded()
  const from = await first.boundingBox()
  const to = await last.boundingBox()
  await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2)
  await page.mouse.down()
  await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 4 })
  await page.mouse.up()
  assert.match(await page.getByLabel('Start', { exact: true }).inputValue(), /T10:00/)
  assert.match(await page.getByLabel('End', { exact: true }).inputValue(), /T11:30/)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  // The accessible name starts with the visible date (WCAG 2.5.3).
  const heading = page.getByRole('button', { name: /New all-day event on/ })
  assert.ok((await heading.getAttribute('aria-label')).startsWith(await heading.innerText()))
  await heading.click()
  assert.equal(await page.getByLabel('All day').isChecked(), true)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  const budget = page.getByRole('button', { name: /^Budget review,/ })
  // The keyboard opens the event, and closing the dialog gives the focus back to it.
  await budget.press('Enter')
  await page.getByRole('dialog', { name: 'Edit event' }).waitFor()
  await page.keyboard.press('Escape')
  await page.getByRole('dialog', { name: 'Edit event' }).waitFor({ state: 'hidden' })
  assert.ok(await budget.evaluate(node => node === document.activeElement), 'the focus did not return to the event: '
    + await page.evaluate(() => document.activeElement?.outerHTML.slice(0, 200)))
  // An event of half an hour is too low for both lines, but its time stays whole.
  const [shown, needed] = await budget.evaluate(node => {
    const slot = node.closest('.timed')
    const height = slot.style.height
    slot.style.height = '1.5rem'
    const time = node.querySelector('span')
    const heights = [time.clientHeight, time.scrollHeight]
    slot.style.height = height
    return heights
  })
  assert.ok(shown >= needed, 'the time of a short event is cut: ' + shown + ' of ' + needed + ' pixels')
  await budget.dragTo(last)
  await budget.click()
  assert.match(await page.getByLabel('Start', { exact: true }).inputValue(), /T11:00/)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  const resize = page.getByRole('button', { name: 'Change duration of Budget review' })
  await resize.dragTo(page.getByRole('button', { name: /New event on .* at 12:30/ }))
  await budget.click()
  assert.match(await page.getByLabel('End', { exact: true }).inputValue(), /T13:00/)
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.setViewportSize({ width: 320, height: 800 })
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 320)
  const workspace = page.locator('.calendar')
  const light = await workspace.evaluate(node => getComputedStyle(node).backgroundColor)
  await page.evaluate(() => { document.documentElement.dataset.theme = 'dark' })
  assert.notEqual(await workspace.evaluate(node => getComputedStyle(node).backgroundColor), light)
  await page.getByLabel('View', { exact: true }).selectOption('agenda')
  await page.getByRole('button', { name: /^Budget review,/ }).click()
  page.once('dialog', dialog => dialog.accept())
  await page.getByRole('button', { name: 'Delete', exact: true }).click()
  await page.getByText('No events in this date range.').waitFor()
  await page.setViewportSize({ width: 1280, height: 900 })
  await page.getByRole('button', { name: 'New calendar', exact: true }).click()
  await page.getByLabel('Calendar name').fill('Family')
  await page.getByRole('button', { name: 'Save', exact: true }).click()
  const family = page.getByRole('checkbox', { name: 'Family' })
  await family.waitFor()
  await page.getByRole('button', { name: 'New event', exact: true }).click()
  await page.getByLabel('Title').fill('Family reminder')
  await page.getByRole('button', { name: 'More options' }).click()
  await page.getByLabel('Event calendar', { exact: true }).selectOption({ label: 'Family' })
  await page.getByLabel('Repeat', { exact: true }).selectOption('otherDay')
  await page.getByLabel('Ends', { exact: true }).selectOption('count')
  await page.getByLabel('Occurrences').fill('3')
  await page.getByLabel('Timezone', { exact: true }).fill('New York · America')
  const starts = page.getByLabel('Start', { exact: true })
  const originalStart = await starts.inputValue()
  await starts.fill('2026-11-01T01:30')
  await page.getByLabel('Repeated start time', { exact: true }).waitFor()
  await starts.fill(originalStart)
  await page.getByLabel('Repeated start time', { exact: true }).waitFor({ state:'hidden' })
  await page.getByRole('button', { name:'Save', exact:true }).click()
  const reminder = page.getByRole('button', { name:/^Family reminder,/ })
  await reminder.waitFor()
  await family.uncheck()
  await reminder.waitFor({ state:'hidden' })
  await family.check()
  await reminder.waitFor()
  const submitted = await page.evaluate(() => window.readLastWrite())
  assert.deepEqual(submitted.details.repeat, { frequency:'daily', interval:2, end:{ kind:'count', count:3 } })
  assert.equal(submitted.details.when.timezone, 'America/New_York')
  // The page clock (installed before load) runs naturally until paused just before the reminder's minute boundary,
  // so the test sees the reminder appear when the boundary passes, not merely at some later clock tick.
  await page.getByRole('button', { name:'New event', exact:true }).click()
  await page.getByLabel('Title').fill('Next minute fixture')
  await page.getByRole('button', { name:'More options', exact:true }).click()
  const boundary = Math.ceil((await page.evaluate(() => Date.now()) + 20000) / 60000) * 60000
  await page.getByLabel('Start', { exact:true }).fill(new Date(boundary).toISOString().slice(0, 16))
  await page.getByLabel('End', { exact:true }).fill(new Date(boundary + 30 * 60000).toISOString().slice(0, 16))
  await page.getByLabel('At start', { exact:true }).check()
  await page.getByRole('button', { name:'Save', exact:true }).click()
  const notifications = page.getByLabel('Event reminders')
  await page.waitForFunction(() => window.readLastWrite()?.details?.title === 'Next minute fixture')
  await page.clock.pauseAt(boundary - 1000)
  assert.equal(await notifications.getByText('Next minute fixture', { exact:true }).count(), 0)
  await page.clock.runFor(2000)
  await notifications.getByText('Next minute fixture', { exact:true }).waitFor({ timeout:2000 })
  await page.clock.resume()
  await notifications.getByRole('button', { name:'Dismiss reminder', exact:true }).click()
  await notifications.waitFor({ state:'hidden' })
  const rooms = page.getByRole('button', {name:'Rooms and equipment', exact:true})
  const booking = page.getByRole('dialog', {name:'Rooms and equipment'})
  await rooms.press('Enter')
  await booking.getByRole('button', {name:'Manage resources'}).click()
  await booking.getByLabel('Name', {exact:true}).fill('Studio')
  await booking.getByLabel('Maximum occurrences').fill('4')
  await booking.getByLabel('Open for booking', {exact:false}).check()
  await booking.getByRole('button', {name:'Save resource'}).click()
  await booking.getByText('Available for booking.', {exact:true}).waitFor()
  const tomorrow = await page.evaluate(() => new Date(Date.now() + 86400000).toISOString().slice(0, 10))
  await booking.getByLabel('Reservation start').fill(tomorrow + 'T10:00')
  await booking.getByLabel('Reservation end').fill(tomorrow + 'T11:00')
  await booking.getByRole('combobox', {name:'Repeat', exact:true}).selectOption('weekly')
  await booking.getByLabel('Occurrences', {exact:true}).fill('3')
  const reserve = booking.getByRole('button', {name:'Reserve', exact:true})
  await reserve.click()
  await booking.getByRole('alert').filter({hasText:'Already reserved'}).waitFor()
  await booking.getByLabel('Reservation start').fill(tomorrow + 'T10:15')
  await reserve.click()
  await booking.getByRole('alert').filter({hasText:'result is uncertain'}).waitFor()
  await reserve.click()
  await booking.waitFor({state:'hidden'})
  const reserved = page.getByRole('button', {name:/^Reserved · Studio,/})
  await reserved.waitFor()
  const writes = await page.evaluate(() => window.bookingWrites)
  assert.notEqual(writes[0].key, writes[1].key)
  assert.deepEqual(writes[1], writes[2])
  assert.equal(writes[2].change.schedule.count, 3)
  assert.equal(writes[2].change.schedule.frequency, 'weekly')
  for (const view of ['day', 'month', 'week', 'agenda']) {
    await page.getByLabel('View', {exact:true}).selectOption(view)
    await reserved.waitFor()
  }
  await reserved.click()
  await booking.getByLabel('Reservation end').fill(tomorrow + 'T11:15')
  await booking.getByRole('button', {name:'Save reservation'}).click()
  await booking.waitFor({state:'hidden'})
  await reserved.filter({hasText:'11:15'}).waitFor()
  await page.setViewportSize({width:320, height:800})
  await reserved.press('Enter')
  await booking.getByText('Changes apply to the whole series.').waitFor()
  assert.ok(await booking.evaluate(node => node.scrollWidth <= node.clientWidth))
  page.once('dialog', confirmation => confirmation.accept())
  await booking.getByRole('button', {name:'Cancel reservation'}).click()
  await reserved.waitFor({state:'hidden'})
  const change = await page.evaluate(() => window.bookingWrites.at(-1).change)
  assert.equal(change.operation, 'cancel')
  assert.equal(change.revision, 2)
  await page.setViewportSize({width:1280, height:900})
  await page.evaluate(() => window.resourceManager = false)
  await rooms.press('Enter')
  await booking.getByLabel('Room or equipment').waitFor()
  assert.equal(await booking.getByRole('button', {name:'Manage resources'}).count(), 0)
  await page.keyboard.press('Escape')
  console.log('Calendar Chromium fixture passed room policy, conflict recovery, safe retry, all four views, rescheduling and cancellation.')
  // Hours kept by an older browser are imported although managed hours apply, but never against a lock.
  for (const locked of [false, true]) {
    const upgrade = await browser.newPage({ timezoneId: 'UTC' })
    upgrade.setDefaultTimeout(8000)
    upgrade.on('pageerror', error => failures.push(error.message))
    await upgrade.addInitScript(locked => {
      window.fixtureUser = {actorId:'upgraded'}
      window.schedulingPreferences = {start:480,end:540,showTime:true,inherited:true,source:'organization',unsaved:true,locked}
      localStorage.setItem('fp.calendar.schedule.test.upgraded', JSON.stringify({start:'07:00',end:'15:00',showTime:false}))
    }, locked)
    await upgrade.goto('http://127.0.0.1:' + server.address().port)
    await upgrade.getByRole('button', { name: 'Find a meeting time', exact: true }).click()
    await upgrade.getByText(locked ? 'Working hours 08:00–09:00' : 'Working hours 07:00–15:00', {exact:true}).waitFor()
    assert.deepEqual(await upgrade.evaluate(() => window.preferenceWrites ?? []), locked ? []
      : [{start:420,end:900,showTime:false,initialize:true,inherit:false,indicatorOnly:false}])
    assert.equal(await upgrade.evaluate(() => localStorage.getItem('fp.calendar.schedule.test.upgraded') !== null), locked)
    await upgrade.close()
  }
  const crowded = await browser.newPage({ timezoneId: 'UTC' })
  crowded.setDefaultTimeout(8000)
  crowded.on('pageerror', error => failures.push(error.message))
  const crowdedDay = new Date().toISOString().slice(0, 10)
  await crowded.addInitScript(day => { window.crowdedDay = day }, crowdedDay)
  await crowded.goto('http://127.0.0.1:' + server.address().port)
  const missing = crowded.getByText(/Events that are too large to show together/)
  await missing.waitFor()
  // Only the crowded day is named. The other days were read in parts.
  assert.deepEqual((await missing.textContent()).match(/\d{4}-\d{2}-\d{2}/g), [crowdedDay])
  // Every other day of the week shows its occurrence, although the week was read in several parts.
  assert.equal(await crowded.getByRole('button', {name:/Limited holiday/}).count(), 6)
  await crowded.getByText(/Reminders do not appear for/).waitFor()
  const downloads = []
  crowded.on('download', download => downloads.push(download.suggestedFilename()))
  await crowded.getByLabel('Calendar settings',{exact:true}).press('Enter')
  await crowded.getByRole('button',{name:'Export calendar',exact:true}).click()
  const exportDialog = crowded.getByRole('dialog',{name:'Export calendar'})
  await exportDialog.getByRole('button',{name:'Download ICS'}).click()
  await exportDialog.waitFor({state:'hidden'})
  assert.deepEqual(exported, [null, mailOperation])
  assert.deepEqual(downloads, ['calendar-1-of-2.ics', 'calendar-2-of-2.ics'])
  await crowded.close()
  console.log('Calendar Chromium fixture passed reading a crowded range in parts and exporting in several files.')
  // A crowded shared calendar is named, and the member can remove it and take it back.
  const shared = await browser.newPage({ timezoneId: 'UTC', viewport: { width: 1280, height: 900 } })
  shared.setDefaultTimeout(8000)
  shared.on('pageerror', error => failures.push(error.message))
  await shared.goto('http://127.0.0.1:' + server.address().port)
  await shared.evaluate(() => {
    const id = '6d7f4fe5-1c0f-4b4e-9b5c-0f3f0a2c9d11'
    window.receiveCalendar({id, name:'Crowded team', color:'#23716c', access:'availability'})
    window.omittedCalendars = [{calendarId:id, name:'Crowded team', reason:'events'}]
    window.invitations = Array.from({length:130}, (_, index) => ({eventId:'event-' + index, eventRevision:1,
      title:'Invitation ' + index, date:'2026-12-08', role:'required', response:'awaitingResponse'}))
  })
  await shared.getByRole('button', {name:'New calendar', exact:true}).click()
  await shared.getByLabel('Calendar name').fill('Refresh')
  await shared.getByRole('button', {name:'Save', exact:true}).click()
  await shared.getByLabel('View', {exact:true}).selectOption('month')
  const notice = shared.getByRole('status').filter({hasText:'Crowded team'})
  await notice.waitFor()
  await shared.getByRole('button', {name:'Remove Crowded team from my calendars'}).click()
  await notice.waitFor({state:'detached'})
  await shared.getByRole('button', {name:'Show Crowded team again'}).click()
  await shared.getByRole('button', {name:'Remove Crowded team from my calendars'}).waitFor()
  await shared.getByRole('button', {name:/Invitations/}).click()
  const inbox = shared.getByRole('dialog', {name:'Invitations'})
  await inbox.getByRole('heading', {name:'Invitation 99', exact:true}).waitFor()
  assert.equal(await inbox.getByRole('heading', {name:/^Invitation \d/}).count(), 100)
  await inbox.getByRole('button', {name:'Show more invitations'}).click()
  await inbox.getByRole('heading', {name:'Invitation 129', exact:true}).waitFor()
  assert.equal(await inbox.getByRole('button', {name:'Show more invitations'}).count(), 0)
  await shared.close()
  console.log('Calendar Chromium fixture passed a named crowded calendar, removing and restoring it, and further invitations.')
  // What other people write is shown as text. Nothing in it becomes part of the page.
  const markup = '<img src="x" onerror="window.injected=1"><script>window.injected=1</script>'
  const control = await browser.newPage()
  await control.setContent(markup)
  await control.waitForFunction(() => window.injected === 1)
  await control.close()
  const onlyText = async (tab, place) => assert.deepEqual(await tab.evaluate(() => [window.injected ?? null,
    document.querySelectorAll('img[src="x"]').length, [...document.scripts].filter(script => script.text === 'window.injected=1').length]),
    [null, 0, 0], place + ' made elements of the text')
  const strange = await browser.newPage({ timezoneId: 'UTC', viewport: { width: 1280, height: 900 } })
  strange.setDefaultTimeout(8000)
  strange.on('pageerror', error => failures.push(error.message))
  await strange.goto('http://127.0.0.1:' + server.address().port)
  await strange.evaluate(text => {
    window.omittedCalendars = [{calendarId:'6d7f4fe5-1c0f-4b4e-9b5c-0f3f0a2c9d11', name:text, reason:'events'}]
    window.invitations = [{eventId:'event-1', eventRevision:1, title:text, date:'2026-12-08', role:'required', response:'awaitingResponse'}]
  }, markup)
  await strange.getByRole('button', {name:'New calendar', exact:true}).click()
  await strange.getByLabel('Calendar name').fill(markup)
  await strange.getByRole('button', {name:'Save', exact:true}).click()
  await strange.getByRole('checkbox', {name:markup}).waitFor()
  await onlyText(strange, 'the list of calendars')
  await strange.getByRole('button', {name:'New event', exact:true}).click()
  await strange.getByLabel('Title').fill(markup)
  await strange.getByRole('button', {name:'More options'}).click()
  await strange.getByLabel('Location').fill(markup)
  await strange.getByLabel('Description').fill(markup)
  await strange.getByRole('button', {name:'Save', exact:true}).click()
  const strangeEvent = strange.getByRole('button').filter({hasText:markup}).first()
  for (const view of ['day', 'month', 'agenda', 'week']) {
    await strange.getByLabel('View', {exact:true}).selectOption(view)
    await strangeEvent.waitFor()
    await strange.getByRole('status').filter({hasText:markup}).waitFor()
    await onlyText(strange, 'the view ' + view)
  }
  await strangeEvent.press('Enter')
  assert.equal(await strange.getByLabel('Description').inputValue(), markup)
  await onlyText(strange, 'the event')
  await strange.getByRole('button', {name:'Cancel', exact:true}).click()
  await strange.getByRole('button', {name:/Invitations/}).click()
  const strangeInbox = strange.getByRole('dialog', {name:'Invitations'})
  await strangeInbox.getByRole('heading', {name:markup, exact:true}).waitFor()
  await onlyText(strange, 'the invitations')
  await strange.keyboard.press('Escape')
  await strangeInbox.waitFor({state:'hidden'})
  await strange.getByLabel('Calendar settings', {exact:true}).press('Enter')
  await strange.getByRole('button', {name:'Import calendar', exact:true}).click()
  const strangeImport = strange.getByRole('dialog', {name:'Import calendar'})
  await strangeImport.getByLabel('ICS file').setInputFiles({name:'strange.ics', mimeType:'text/calendar',
    buffer:Buffer.from(receivedIcs.replace('VERSION:2.0', 'VERSION:2.0\r\nX-WR-CALNAME:' + markup))})
  await strangeImport.getByRole('button', {name:'Preview import'}).click()
  await strangeImport.locator('bdi').filter({hasText:markup}).waitFor()
  await onlyText(strange, 'the preview of an import')
  await strange.close()

  // Text left in the attendee field must never be lost without a word when the event is saved.
  const guests = await browser.newPage({ timezoneId: 'UTC', viewport: { width: 1280, height: 900 } })
  guests.setDefaultTimeout(8000)
  guests.on('pageerror', error => failures.push(error.message))
  await guests.goto('http://127.0.0.1:' + server.address().port)
  await guests.evaluate(() => window.setContactsBinding(true))
  const guest = guests.getByLabel('Attendee email or name')
  const saveGuests = guests.getByRole('button', {name:'Save', exact:true})
  const frank = guests.getByRole('button', {name:'Frank Fixture · frank@example.test'})
  const compose = async title => {
    await guests.getByRole('button', {name:'New event', exact:true}).click()
    await guests.getByLabel('Title').fill(title)
    await guests.getByRole('button', {name:'More options'}).click()
  }
  // The browser reports a closed dialog a moment after it is hidden. The Dialog of the design system closes again
  // when that report arrives, also an editor that was opened in between, so the next step waits for the report.
  await guests.evaluate(() => {
    window.closings = 0
    document.addEventListener('close', () => window.closings++, true)
  })
  let closings = 0
  const closed = async () => {
    await guests.waitForFunction(count => window.closings === count, ++closings)
    assert.equal(await guests.locator('dialog[open]').count(), 0)
  }
  const savedGuests = async (title, expected) => {
    await closed()
    const {details} = await guests.evaluate(() => window.readLastWrite())
    assert.equal(details.title, title)
    assert.deepEqual((details.attendees ?? []).map(entry => entry.email), expected, title)
  }
  const stopped = async (title, text) => {
    const alert = guests.getByRole('alert').filter({hasText:'The event is not saved yet.'})
    await alert.waitFor()
    assert.equal(await alert.count(), 1)
    assert.equal(await guest.inputValue(), text)
    assert.equal(await guest.evaluate(field => field === document.activeElement), true, title + ': focus')
    assert.equal(await guest.getAttribute('aria-invalid'), 'true')
    assert.equal(await guest.evaluate(field => document.getElementById(field.getAttribute('aria-describedby'))?.textContent),
      await alert.textContent())
    assert.notEqual(await guests.evaluate(() => window.readLastWrite()?.details?.title), title)
    return alert
  }

  await compose('Typed address')
  await guest.fill('guest@example.test')
  await guests.getByLabel('Attendee role').selectOption('optional')
  await saveGuests.click()
  await savedGuests('Typed address', ['guest@example.test'])
  assert.equal(await guests.evaluate(() => window.readLastWrite().details.attendees[0].role), 'optional')

  await compose('Second address')
  await guest.fill('first@example.test')
  await guest.press('Enter')
  await guest.fill(' second@example.test ')
  await saveGuests.click()
  await savedGuests('Second address', ['first@example.test', 'second@example.test'])

  await compose('Enter in another field')
  await guest.fill('guest@example.test')
  await guests.getByLabel('Location').press('Enter')
  await savedGuests('Enter in another field', ['guest@example.test'])

  await compose('Listed twice')
  await guest.fill('guest@example.test')
  await guest.press('Enter')
  await guest.fill('GUEST@example.test')
  await saveGuests.click()
  await savedGuests('Listed twice', ['guest@example.test'])

  await compose('Name with a suggestion')
  await guest.fill('Frank')
  await frank.waitFor()
  await saveGuests.click()
  const earlier = await (await stopped('Name with a suggestion', 'Frank')).elementHandle()
  // A second attempt is announced again: the message is a new element.
  await saveGuests.click()
  await stopped('Name with a suggestion', 'Frank')
  assert.equal(await earlier.evaluate(element => element.isConnected), false)
  await guests.getByLabel('Location').press('Enter')
  await stopped('Name with a suggestion', 'Frank')
  await frank.click()
  await guests.getByRole('alert').waitFor({state:'hidden'})
  await saveGuests.click()
  await savedGuests('Name with a suggestion', ['frank@example.test'])

  for (const text of ['guest', 'guest@example.test, other', 'Frank <frank@example.test>', 'guest@example.test,']) {
    await compose('Refused ' + text)
    await guest.fill(text)
    await guest.press('Enter')
    await guests.getByRole('alert').filter({hasText:'Enter an email address.'}).waitFor()
    await saveGuests.click()
    await stopped('Refused ' + text, text)
    await guest.fill('')
    await guests.getByRole('alert').waitFor({state:'hidden'})
    await saveGuests.click()
    await savedGuests('Refused ' + text, [])
  }

  // A complete typed address wins over an open suggestion.
  for (const [title, finish] of [['Enter', () => guest.press('Enter')],
    ['Add', () => guests.getByRole('button', {name:'Add', exact:true}).click()], ['Save', () => {}]]) {
    await compose('Open suggestion ' + title)
    await guest.fill('k@example.test')
    await frank.waitFor()
    await finish()
    await saveGuests.click()
    await savedGuests('Open suggestion ' + title, ['k@example.test'])
  }

  await compose('Full list')
  for (let index = 1; index <= 50; index++) { await guest.fill('g' + index + '@example.test'); await guest.press('Enter') }
  await guest.fill('g51@example.test')
  await saveGuests.click()
  assert.match(await (await stopped('Full list', 'g51@example.test')).textContent(), /50 attendees/)
  await guest.fill('')
  await saveGuests.click()
  await savedGuests('Full list', Array.from({length:50}, (_, index) => 'g' + (index + 1) + '@example.test'))

  // The text of a cancelled editor does not reach the next event.
  const reopen = title => guests.locator('button.event').filter({hasText:title}).first().press('Enter')
  await reopen('Typed address')
  await guest.fill('stray@example.test')
  await guests.getByRole('button', {name:'Cancel', exact:true}).click()
  await closed()
  await reopen('Second address')
  await guest.waitFor()
  assert.equal(await guest.inputValue(), '')
  await saveGuests.click()
  await savedGuests('Second address', ['first@example.test', 'second@example.test'])
  // Deleting does not ask for the text in the field.
  await reopen('Second address')
  await guest.fill('Frank')
  guests.once('dialog', dialog => void dialog.accept())
  await guests.getByRole('button', {name:'Delete', exact:true}).click()
  await closed()
  assert.equal(await guests.evaluate(() => window.readLastWrite().operation), 'delete')
  await guests.close()
  console.log('Calendar Chromium fixture passed text left in the attendee field: taken over or the save stops.')
  console.log('Calendar Chromium fixture passed markup in calendar names, events, invitations and an imported file: it stays text.')
  assert.deepEqual(failures, [])
  console.log('Calendar Chromium fixture passed navigation, event editing, drag, resize, responsive and dark layouts, recurrence, Contacts binding withdrawal, manual and suggested attendees, reminder selection and scheduling assistance.')
} finally {
  await browser.close()
  server.close()
}
