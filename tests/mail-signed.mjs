import assert from 'node:assert/strict'
import {createHmac} from 'node:crypto'
import { readFile, writeFile } from 'node:fs/promises'
import { chromium } from 'playwright-core'

// Runs against an isolated signed fixture with real Mail and Contacts enabled.
const origin=process.env.CALENDAR_MAIL_FIXTURE_ORIGIN
const org=process.env.CALENDAR_MAIL_FIXTURE_ORGANIZATION
assert.ok(origin && org, 'Supply the isolated Shell origin and test organization')
const calendar='/api/v1/plugins/org.fuzzypeanut.calendar'
const mail='/api/v1/plugins/org.fuzzypeanut.mail'
const headers={'X-FP-Organization':org,Origin:origin}
const args=['--no-sandbox']
if (process.env.CALENDAR_MAIL_FIXTURE_ADDRESS) {
    args.push('--host-resolver-rules=MAP '+new URL(origin).hostname+' '+process.env.CALENDAR_MAIL_FIXTURE_ADDRESS)
}
const browser=await chromium.launch({args})
const opts={ignoreHTTPSErrors:true,timezoneId:'UTC'}
const alice=await browser.newContext({...opts,storageState:'/state/session-'+new URL(origin).port+'.json'})
const recipientSession=process.env.CALENDAR_MAIL_RECIPIENT_SESSION
const bob=await browser.newContext({ ...opts, storageState: recipientSession })
const meeting=process.env.CALENDAR_MAIL_FIXTURE_MEETING ?? 'Joint signed scheduling review'
const eventFile=process.env.CALENDAR_MAIL_FIXTURE_EVENT ?? '/state/joint-event.json'
async function request(ctx,path,options={}) {
    const result=await ctx.request.fetch(origin+path,{...options,headers:{...headers,...options.headers}})
    const content=await result.json()
    assert.ok(result.ok(),JSON.stringify({path,status:result.status(),content}))
    return content
}
async function eventually(check) {
    for (let i=0;i<45;i++) { if (await check()) return; await new Promise(r=>setTimeout(r,1000)) }
    throw new Error('Timed out waiting on the real mailbox and Mail status')
}
const view=plugin=>origin+'/apps/'+org+'/org.fuzzypeanut.'+plugin
try {
    if (process.argv[2]==='send') {
        const page=await alice.newPage()
        if (!process.env.CALENDAR_MAIL_REUSE_CONTACT) {
        await page.goto(view('contacts'))
        await page.getByRole('button',{name:'New contact',exact:true}).click()
        await page.getByLabel('Display name',{exact:true}).fill('Bob Joint Fixture')
        await page.getByLabel('Email address',{exact:true}).fill('bob@example.test')
        await page.getByRole('button',{name:'Save contact',exact:true}).click()
        await page.getByRole('heading',{name:'Bob Joint Fixture',exact:true}).waitFor()
        }
        await page.goto(view('calendar'))
        await page.getByRole('button',{name:'New event',exact:true}).click()
        await page.getByLabel('Title').fill(meeting)
        await page.getByRole('button',{name:'More options'}).click()
        await page.getByLabel('Attendee email or name').fill('Bob Joint')
        await page.getByRole('button',{name:'Bob Joint Fixture · bob@example.test'}).click()
        const saved=page.waitForResponse(res=>res.url().endsWith(calendar+'/events')&&res.request().method()==='POST')
        await page.getByRole('button',{name:'Save',exact:true}).click()
        const event=await (await saved).json()
        assert.ok(event.id)
        await page.getByRole('button',{name:new RegExp('^'+meeting+',')}).click()
        await page.getByRole('button',{name:'Check Mail accounts and delivery'}).click()
        await page.getByLabel('Sending account').locator('option').filter({hasText:'alice@example.test'}).waitFor({state:'attached'})
        const sender=(await request(alice,mail+'/scheduling/senders')).items[0]
        await page.getByLabel('Sending account').selectOption(sender.accountId)
        const sent=page.waitForResponse(res=>res.url().endsWith(mail+'/scheduling/messages')&&res.request().method()==='POST')
        await page.getByRole('button',{name:'Send invitations',exact:true}).click()
        const confirmed=await sent
        assert.equal(confirmed.status(),202,await confirmed.text())
        const out=await confirmed.json()
        const expectedStatus=process.env.CALENDAR_MAIL_FAULT === 'failed' ? 'failed' : process.env.CALENDAR_MAIL_FAULT ? 'unknown' : 'relayed'
        await eventually(async ()=>(await request(alice,mail+'/scheduling/message?operation='+out.operationId)).submission.status===expectedStatus)
        const roster=await request(alice,calendar+'/mail-scheduling?eventId='+event.id)
        assert.equal(roster.operations.length,1)
        assert.equal(roster.operations[0].operationId,out.operationId)
        const replay=await request(alice,mail+'/scheduling/messages',{method:'POST',data:roster.operations[0]})
        assert.equal(replay.submission.id,out.submission.id)
        await writeFile(eventFile,JSON.stringify({...event,operation:out.operationId}),{mode:0o600})
        if (expectedStatus==='unknown') {
            assert.equal(replay.submission.status,'unknown')
            await page.getByRole('button',{name:'Check Mail accounts and delivery'}).click()
            await page.getByText(/Possibly sent/).waitFor()
            page.once('dialog',dialog=>dialog.dismiss())
            await page.getByRole('button',{name:'Resubmit',exact:true}).click()
            assert.equal((await request(alice,mail+'/scheduling/message?operation='+out.operationId)).submission.status,'unknown')
            const confirmation=page.waitForResponse(res=>res.url().includes('/scheduling/message/resubmit?'))
            page.once('dialog',dialog=>dialog.accept())
            await page.getByRole('button',{name:'Resubmit',exact:true}).click()
            const confirmed=await confirmation
            assert.equal(confirmed.status(),202,await confirmed.text())
            assert.equal((await confirmed.json()).submission.id,out.submission.id)
            await eventually(async ()=>(await request(alice,mail+'/scheduling/message?operation='+out.operationId)).submission.status==='relayed')
            console.log('PASS real ambiguous SMTP outcome, replay, declined confirmation and explicit same-operation resubmission')
        } else if (expectedStatus==='failed') {
            assert.equal(replay.submission.status,'failed')
            assert.ok(replay.submission.errorCode)
            await page.getByRole('button',{name:'Check Mail accounts and delivery'}).click()
            const resubmitted=page.waitForResponse(res=>res.url().includes('/scheduling/message/resubmit?'))
            await page.getByRole('button',{name:'Resubmit',exact:true}).click()
            const response=await resubmitted
            assert.equal(response.status(),202,await response.text())
            assert.equal((await response.json()).submission.id,out.submission.id)
            await eventually(async ()=>(await request(alice,mail+'/scheduling/message?operation='+out.operationId)).submission.status==='relayed')
            console.log('PASS real permanent SMTP refusal and deliberate resubmission of the same operation')
        } else console.log('PASS real signed Contacts autocomplete, Calendar submission, accepted SMTP status and replay identity')
    } else if (process.argv[2]==='check') {
        const event=JSON.parse(await readFile(eventFile,'utf8'))
        const page=await alice.newPage()
        await page.goto(view('calendar'))
        await page.getByRole('button',{name:new RegExp('^'+meeting+',')}).click()
        await page.getByRole('button',{name:'Check email replies'}).click()
        await eventually(async ()=>(await request(alice,calendar+'/mail-scheduling?eventId='+event.id)).responses
            .some(r=>r.attendee==='bob@example.test' && r.response==='declined' && r.provenance==='unverified-email'))
        assert.equal(await page.getByLabel('Title').inputValue(),meeting)
        console.log('PASS Calendar applies real declined RSVP, preserves event content and labels email provenance')
    } else if (process.argv[2]==='updates') {
        const saved=JSON.parse(await readFile(eventFile,'utf8'))
        const page=await alice.newPage()
        await page.goto(view('calendar'))
        await page.getByRole('button',{name:new RegExp('^'+meeting+',')}).click()
        await page.getByLabel('Title').fill(meeting+' changed')
        await page.getByRole('button',{name:'Save',exact:true}).click()
        await page.getByRole('button',{name:new RegExp('^'+meeting+' changed,')}).click()
        await page.getByRole('button',{name:'Check Mail accounts and delivery'}).click()
        const update=page.waitForResponse(res=>res.url().endsWith(mail+'/scheduling/messages')&&res.request().method()==='POST')
        await page.getByRole('button',{name:'Send update',exact:true}).click()
        const updateRes=await update
        assert.equal(updateRes.status(),202,await updateRes.text())
        const changed=await updateRes.json()
        assert.notEqual(changed.operationId,saved.operation)
        await eventually(async ()=>(await request(alice,mail+'/scheduling/message?operation='+changed.operationId)).submission.status==='relayed')
        const ops=(await request(alice,calendar+'/mail-scheduling?eventId='+saved.id)).operations
        const changedPayload=ops.find(item=>item.operationId===changed.operationId)
        assert.ok(changedPayload.calendar.includes('UID:'+saved.id+'@calendar.fuzzypeanut'))
        assert.ok(changedPayload.calendar.includes('SEQUENCE:2'))
        const cancellation=page.waitForResponse(res=>res.url().endsWith(mail+'/scheduling/messages')&&res.request().method()==='POST')
        page.once('dialog',dialog=>dialog.accept())
        await page.getByRole('button',{name:'Send cancellation',exact:true}).click()
        const cancelRes=await cancellation
        assert.equal(cancelRes.status(),202,await cancelRes.text())
        const cancelled=await cancelRes.json()
        await eventually(async ()=>(await request(alice,mail+'/scheduling/message?operation='+cancelled.operationId)).submission.status==='relayed')
        console.log('PASS signed Calendar restart persisted organizer delivery, event update and cancellation reached SMTP')
    } else if (process.argv[2] === 'respond') {
        if (!recipientSession) {
            const credentials=JSON.parse(await readFile('/state/bob-browser.json','utf8'))
            if (Date.now()%30000>27000) await new Promise(r=>setTimeout(r,3500))
            const alphabet='ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
            const bits=(await readFile('/state/bob-seed','utf8')).trim().split('').map(c=>alphabet.indexOf(c).toString(2).padStart(5,'0')).join('')
            const key=Buffer.from(bits.match(/.{8}/g).map(value=>parseInt(value,2)))
            const counter=Buffer.alloc(8)
            counter.writeBigUInt64BE(BigInt(Math.floor(Date.now()/30000)))
            const digest=createHmac('sha1',key).update(counter).digest()
            credentials.code=String((digest.readUInt32BE(digest.at(-1)&15)&0x7fffffff)%1000000).padStart(6,'0')
            await request(bob,'/api/v1/auth/local/login',{method:'POST',data:credentials})
        }
        await bob.storageState({path:'/state/bob-session.json'})
        const page=await bob.newPage()
        await page.goto(view('mail'))
        if ((await request(bob,mail+'/scheduling/senders')).items.length===0) {
        await page.getByRole('button',{name:'Connect a mailbox'}).first().click()
        await page.getByLabel('Your name').fill('Bob Joint Fixture')
        await page.getByLabel('Email address').fill('bob@example.test')
        await page.getByLabel('Password',{exact:true}).fill(await readFile('/state/bob-mail-password','utf8'))
        await page.getByRole('button',{name:'Test connection'}).click()
        await page.getByRole('list',{name:'Connection test results'}).getByText('Connected securely').nth(1).waitFor()
        await page.getByRole('button',{name:'Connect',exact:true}).click()
        }
        const event=JSON.parse(await readFile(eventFile,'utf8'))
        let recipientAccount
        await eventually(async ()=>{
            recipientAccount=(await request(bob,mail+'/scheduling/senders')).items[0]?.accountId
            return Boolean(recipientAccount)
        })
        let invitation
        await eventually(async ()=>{
            await request(bob,mail+'/accounts/sync?id='+recipientAccount,{method:'POST'})
            const list=await request(bob,mail+'/messages?view=inbox&limit=100')
            for (const item of list.items.filter(item=>item.subject==='Calendar invitation')) {
                const message=await request(bob,mail+'/message?id='+item.id)
                if (message.body.invitation?.uid===event.id+'@calendar.fuzzypeanut') {
                    invitation=item.id
                    return true
                }
            }
            return false
        })
        const ownerPage=await alice.newPage()
        await ownerPage.goto(view('calendar'))
        await ownerPage.getByRole('button',{name:new RegExp('^'+meeting+',')}).click()
        const organizerAccount=(await request(alice,mail+'/scheduling/senders')).items[0].accountId
        for (const [label,state,subject] of [['accept','accepted','Accepted'],['tentative','tentative','Tentative'],['decline','declined','Declined']]) {
            await new Promise(r=>setTimeout(r,1800))
            const sent=await request(bob,mail+'/invitation/respond',{method:'POST',data:{message:invitation,response:label}})
            assert.ok(sent.submission)
            await request(alice,mail+'/accounts/sync?id='+organizerAccount,{method:'POST'})
            await eventually(async ()=>{
                await request(alice,mail+'/accounts/sync?id='+organizerAccount,{method:'POST'})
                const list=await request(alice,mail+'/messages?view=inbox&limit=100')
                const message=list.items.find(item=>item.subject===subject+': '+meeting)
                if (!message) return false
                await request(alice,mail+'/message?id='+message.id)
                return true
            })
            await eventually(async ()=>{
                await ownerPage.getByRole('button',{name:'Check email replies'}).click()
                return (await request(alice,calendar+'/mail-scheduling?eventId='+event.id)).responses
                    .some(r=>r.attendee==='bob@example.test' && r.response===state && r.provenance==='unverified-email')
            })
        }
        await bob.storageState({path:'/state/bob-session.json'})
        console.log('PASS separate authenticated recipient and organizer apply accepted, tentative and declined from real email')
    } else throw new Error('Unknown signed Mail qualification phase')
} finally {await browser.close()}
