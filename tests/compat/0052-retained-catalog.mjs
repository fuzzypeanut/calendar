// Calendar #22, ARM64 install. Losing the disabled catalog after a successful
// disable must not require another mutation, a reload or a longer timeout.
import assert from 'node:assert/strict'

export async function confirmDisable(shell, admin, plugin) {
  const plugins = admin + '/api/v1/admin/plugins'
  const catalog = plugins + '/uninstall'
  let writes = 0
  let reads = 0
  function count(request) {
    if (request.method() === 'PUT' && request.url() === plugins) writes++
    if (request.method() === 'GET' && request.url() === catalog) reads++
  }
  shell.on('request', count)
  await shell.route(catalog, async route => {
    assert.equal(route.request().method(), 'GET')
    await route.abort()
  }, {times: 1})
  await shell.getByRole('dialog', {name: 'Disable plugin'}).getByRole('button', {name: 'Confirm plugin disablement'}).click()
  await shell.getByText(`Disabled ${plugin.name}.`, {exact: true}).waitFor()
  await shell.getByRole('button', {name: `Uninstall ${plugin.pluginId}`, exact: true}).waitFor()
  shell.off('request', count)
  assert.equal(writes, 1, 'disable must not be repeated')
  assert.equal(reads, 2, 'the Shell must retry the failed catalog read once')
}
