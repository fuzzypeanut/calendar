// Run by tests/install.sh in the platform's browser test image, after the platform's own `suite-browser.mjs enroll`
// enrolled the first administrator (/state/account.json, /state/session.json). Adapted from the plugin template for
// Calendar, which the pinned platform's installer already installed from its own copy of this source
// (components/calendar) until PRD 0052 R-6. With /state/install.json (the test-only values tools/release.sh dry-run
// wrote):
//   1. in the workspace, a calendar is written to the platform-built Calendar through the Gateway;
//   2. in the Administrative Shell only, the administrator adds this repository's local directory source, trusted by
//      its index key fingerprint, and trusts the publisher key for org.fuzzypeanut by its fingerprint;
//   3. disables the platform-built Calendar and uninstalls it with its data retained (a stateful plugin changes
//      release only through a reinstall; the Registry refuses an in-place upgrade);
//   4. installs this release from the source with one confirmation, allowing members to use it, and waits until
//      it is installed.
// Then, in the workspace Shell: the released Calendar's route answers through the Gateway with the retained calendar
// from its provisioned database, and its signed module mounts and shows it.
import assert from 'node:assert/strict'
import {createHmac, randomUUID} from 'node:crypto'
import {readFile} from 'node:fs/promises'
import {chromium} from 'playwright-core'
import {confirmDisable} from './compat/0052-retained-catalog.mjs'

const origin = process.env.FP_APP_ORIGIN
const admin = process.env.FP_ADMIN_ORIGIN
const organization = process.env.FP_ORGANIZATION
const plugin = JSON.parse(await readFile('/state/install.json', 'utf8'))
const account = JSON.parse(await readFile('/state/account.json', 'utf8'))
const pass = text => console.log('PASS ' + text)

// Chromium aborts a navigation with ERR_NETWORK_CHANGED while Docker attaches containers on the test host.
async function open(page, url) {
  for (let attempt = 1; ; attempt++) {
    try {
      return await page.goto(url)
    } catch (error) {
      if (attempt >= 5 || !String(error?.message).includes('net::ERR_NETWORK_CHANGED')) throw error
      await new Promise(resolve => setTimeout(resolve, 2000))
    }
  }
}
function totp(input) {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  const bits = input.toUpperCase().replace(/[^A-Z2-7]/g, '').split('').map(c => alphabet.indexOf(c).toString(2).padStart(5, '0')).join('')
  const secret = Buffer.from((bits.match(/.{8}/g) || []).map(value => parseInt(value, 2)))
  const time = Buffer.alloc(8)
  time.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000)))
  const hash = createHmac('sha1', secret).update(time).digest()
  return String((hash.readUInt32BE(hash[19] & 15) & 0x7fffffff) % 1_000_000).padStart(6, '0')
}
// Each authenticator code is accepted once; enrollment used the current one, so wait for the next interval.
async function freshCode(key) {
  await new Promise(resolve => setTimeout(resolve, 30_000 - Date.now() % 30_000 + 500))
  return totp(key)
}

const browser = await chromium.launch({args: ['--no-sandbox']})
const failures = []
try {
  const context = await browser.newContext({ignoreHTTPSErrors: true, viewport: {width: 1440, height: 900},
    reducedMotion: 'reduce', storageState: '/state/session.json'})
  const call = async (method, path, data, expected = [200], key = randomUUID()) => {
    const headers = {'X-FP-Organization': organization, Origin: origin}
    if (method !== 'GET') headers['Idempotency-Key'] = key
    const response = await context.request.fetch(`${origin}/api/v1/plugins/${plugin.pluginId}${path}`, {method, data, headers})
    assert.ok(expected.includes(response.status()), `${method} ${path}: ${response.status()} ${await response.text()}`)
    // A denied Gateway route may have an empty response body.
    if (response.ok()) return response.json()
  }
  const kept = {id: randomUUID(), name: 'Kept across the reinstall', color: '#23716c'}
  // Calendar takes the new calendar's ID as its Idempotency-Key.
  await call('POST', '/calendars', kept, [200, 201], kept.id)
  assert.ok((await call('GET', '/calendars')).some(item => item.id === kept.id))
  pass('the platform-built Calendar stored a calendar through the Gateway')

  const shellContext = await browser.newContext({ignoreHTTPSErrors: true, viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'})
  const shell = await shellContext.newPage()
  shell.setDefaultTimeout(30000)
  shell.on('pageerror', error => failures.push(error.message))
  await open(shell, admin)
  await shell.getByLabel('Sign-in name').fill(account.login)
  await shell.getByLabel('Password', {exact: true}).fill(account.password)
  await shell.getByLabel('Verification code').fill(await freshCode(account.key))
  const signedIn = shell.waitForResponse(response => response.url().endsWith('/api/v1/auth/local/login'))
  await shell.getByRole('button', {name: 'Sign in', exact: true}).click()
  assert.equal((await signedIn).status(), 200)
  const nav = shell.getByRole('navigation', {name: 'Workspace'})
  const organizations = nav.getByRole('combobox', {name: 'Organization'})
  if (await organizations.count()) await organizations.selectOption(organization)

  await nav.getByRole('button', {name: 'Sources', exact: true}).click()
  await shell.getByLabel('Source name').fill(plugin.source)
  await shell.getByLabel('Source address').fill(`file:///sources/${plugin.source}/`)
  await shell.getByLabel('Index key fingerprint (SHA-256)').fill(plugin.indexFingerprint)
  await shell.keyboard.press('Enter')
  const sourceDialog = shell.getByRole('dialog', {name: 'Add source'})
  await sourceDialog.getByText(plugin.indexFingerprint, {exact: true}).waitFor()
  await sourceDialog.getByRole('button', {name: 'Confirm source change'}).click()
  await shell.getByRole('status').filter({hasText: `Added source ${plugin.source}.`}).waitFor()
  pass(`the Administrative Shell added the source ${plugin.source}, trusted by its index key fingerprint`)

  await nav.getByRole('button', {name: 'Publishers', exact: true}).click()
  await shell.getByLabel('Key ID').fill(plugin.keyId)
  await shell.getByLabel('Publisher', {exact: true}).fill(plugin.publisher)
  await shell.getByLabel('Namespace').fill(plugin.namespace)
  await shell.getByLabel('Public key (Ed25519, base64url)').fill(plugin.publisherKey)
  await shell.getByLabel('Key fingerprint (SHA-256)').fill(plugin.publisherFingerprint)
  await shell.getByRole('button', {name: 'Review publisher'}).click()
  const trustDialog = shell.getByRole('dialog', {name: 'Trust publisher'})
  await trustDialog.getByText(plugin.publisherFingerprint, {exact: true}).waitFor()
  await trustDialog.getByRole('checkbox').check()
  await trustDialog.getByRole('button', {name: 'Trust publisher'}).click()
  await shell.getByRole('status').filter({hasText: `Trusted ${plugin.publisher} for ${plugin.namespace}.`}).waitFor()
  pass(`the Administrative Shell trusted the publisher key ${plugin.keyId} for ${plugin.namespace} by its fingerprint`)

  // Disable, then uninstall with the data retained, in Manage plugins (as the platform's reinstall phase does).
  await nav.getByRole('button', {name: 'Manage plugins', exact: true}).click()
  await shell.getByRole('button', {name: `Disable ${plugin.name}`, exact: true}).click()
  await confirmDisable(shell, admin, plugin)
  pass('the Shell recovered a lost disabled-plugin catalog with one read retry and one disable request')
  await shell.getByRole('button', {name: `Uninstall ${plugin.pluginId}`, exact: true}).click()
  const uninstallDialog = shell.getByRole('dialog', {name: 'Uninstall plugin and keep its data'})
  const uncertain = uninstallDialog.getByText('Uninstall could not be confirmed. Retry to check the same request.', {exact: true})
  const rejected = shell.getByText('Uninstall was rejected. Review the current plugin status.', {exact: true})
  async function confirmUninstall() {
    const [request] = await Promise.all([
      shell.waitForRequest(r => r.method() === 'PUT' && r.url() === `${admin}/api/v1/admin/plugins/uninstall`),
      uninstallDialog.getByRole('button', {name: 'Confirm uninstall', exact: true}).click()
    ])
    const headers = request.headers()
    assert.equal(headers['x-fp-organization'], organization)
    assert.deepEqual(request.postDataJSON(), {pluginId: plugin.pluginId})
    assert.ok(headers['idempotency-key'] && headers['if-match'])
    return {key: headers['idempotency-key'], generation: headers['if-match']}
  }
  const original = await confirmUninstall()
  let retried = false
  // Until the controller has removed the workload, the Registry reports the uninstall's cleanup as pending. A view
  // that did not load is opened again.
  const uninstalled = shell.getByRole('table', {name: 'Disabled and uninstalled plugins'}).getByRole('row').filter({hasText: plugin.pluginId})
  const deadline = Date.now() + 600_000
  while (!await uninstalled.getByText('Uninstalled, data retained', {exact: true}).count()) {
    if (Date.now() >= deadline) {
      await shell.screenshot({path: '/evidence/uninstall.png'})
      throw new Error(`${plugin.name} was not uninstalled. Manage plugins shows: ` + await shell.locator('body').innerText())
    }
    await new Promise(resolve => setTimeout(resolve, 3000))
    assert.equal(await rejected.isVisible(), false, 'uninstall rejected')
    if (await uncertain.isVisible()) {
      // A lost response leaves the original command in the dialog, before a cleanup row appears.
      assert.equal(retried, false, 'uninstall still unconfirmed after replay')
      retried = true
      assert.deepEqual(await confirmUninstall(), original, 'replay must reuse the key and generation')
      continue
    }
    const check = uninstalled.getByRole('button', {name: `Check uninstall for ${plugin.pluginId}`, exact: true})
    if (await check.count()) await check.click()
    else if (!await uninstalled.count()) {
      await nav.getByRole('button', {name: 'Available plugins', exact: true}).click()
      await nav.getByRole('button', {name: 'Manage plugins', exact: true}).click()
    }
  }
  assert.equal(await rejected.count(), 0)
  pass(`the platform-built ${plugin.name} was disabled and uninstalled with its data retained in the Administrative Shell`)

  await nav.getByRole('button', {name: 'Available plugins', exact: true}).click()
  // The installer's own source offers its build of Calendar too; this row is the one from this repository's source.
  const offered = shell.getByRole('table', {name: 'Available plugins'}).getByRole('row')
    .filter({has: shell.getByText(`${plugin.pluginId} · ${plugin.source}`, {exact: true})})
  const install = offered.getByRole('button', {name: `Install ${plugin.name} ${plugin.version}`, exact: true})
  try {
    await install.waitFor({timeout: 180_000})
  } finally {
    await shell.screenshot({path: '/evidence/available.png'})
  }
  await install.click()
  const dialog = shell.getByRole('dialog', {name: 'Review plugin installation'})
  const architecture = dialog.getByLabel('Architecture')
  if (await architecture.count()) await architecture.selectOption(plugin.architecture)
  await dialog.getByText('org.fuzzypeanut.calendar.personal', {exact: true}).waitFor({timeout: 120_000})
  await dialog.getByLabel('Allow the signed frontend to run in the application Shell').check()
  await dialog.getByLabel(`Allow members to open ${plugin.name}`).check()
  await dialog.getByRole('combobox', {name: 'Group', exact: true}).selectOption('members')
  const management = dialog.getByRole('checkbox', {name: /org\.fuzzypeanut\.calendar\.administer/})
  await management.waitFor()
  assert.equal(await management.isChecked(), false, 'managing resources must be opt-in')
  await dialog.getByRole('button', {name: 'Confirm installation'}).click()
  await dialog.waitFor({state: 'hidden'})
  // The installer's earlier request for the platform build is listed too; this one carries the dry-run version.
  const row = shell.getByRole('table', {name: 'Installation progress'}).getByRole('row')
    .filter({hasText: plugin.pluginId}).filter({hasText: plugin.version})
  try {
    await row.getByText('Installed').waitFor({timeout: 600_000})
    await offered.getByRole('cell', {name: plugin.version, exact: true}).nth(1).waitFor({timeout: 60_000})
  } finally {
    await shell.screenshot({path: '/evidence/install.png'})
  }
  pass(`one confirmation installed ${plugin.pluginId} ${plugin.version} for ${plugin.architecture} from the signed source: fetched, verified, admitted with its required Contacts dependency, provisioned, enrolled and activated by the platform`)
  await shellContext.close()

  const calendars = await call('GET', '/calendars')
  assert.ok(calendars.some(item => item.id === kept.id && item.name === kept.name), JSON.stringify(calendars))
  pass('the released Calendar route answered through the Gateway after Authorization allowed the member, with the calendar retained in its provisioned database')

  assert.deepEqual(await call('GET', '/resources'), [])
  await call('GET', '/admin/resources', undefined, [403])
  pass('members see the empty resource directory after upgrade and cannot administer it through the personal route')

  const tab = await context.newPage()
  tab.setDefaultTimeout(30000)
  tab.on('pageerror', error => failures.push(error.message))
  const loaded = tab.waitForResponse(response => response.url().endsWith(`/api/v1/plugins/${plugin.pluginId}/calendars`), {timeout: 60000})
  await open(tab, `${origin}/apps/${encodeURIComponent(organization)}/${plugin.pluginId}`)
  assert.equal((await loaded).status(), 200)
  try {
    await tab.getByText(kept.name).first().waitFor()
  } finally {
    await tab.screenshot({path: '/evidence/application.png'})
  }
  pass('the signed Calendar module mounted in the workspace Shell and showed the retained calendar from the plugin route')
  await context.close()
  assert.deepEqual(failures, [], 'no page errors')
} finally {
  await browser.close()
}
