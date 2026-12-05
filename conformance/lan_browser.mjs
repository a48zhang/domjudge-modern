import { createRequire } from 'node:module'
import assert from 'node:assert/strict'

const require = createRequire(new URL('../web/package.json', import.meta.url))
const { chromium } = require('@playwright/test')
const origin = process.env.DJ_SMOKE_BASE || 'http://127.0.0.1:9000'
const password = process.env.DJ_SMOKE_ADMIN_PASSWORD
assert(password, 'DJ_SMOKE_ADMIN_PASSWORD is required for the scratch user')
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM_PATH })
try {
  const context = await browser.newContext({ serviceWorkers: 'block' })
  const outside = []
  await context.route('**/*', route => {
    const url = new URL(route.request().url())
    if (url.origin === origin) return route.continue()
    outside.push(url.origin)
    return route.abort()
  })
  const page = await context.newPage()
  await page.goto(origin + '/login')
  await page.getByRole('textbox', { name: '用户名' }).fill('smoke-admin')
  await page.getByLabel('密码').fill(password)
  await page.getByRole('button', { name: '登录', exact: true }).click()
  await page.waitForURL(origin + '/jury', { timeout: 10000 })
  await page.reload()
  await page.getByRole('link', { name: '管理', exact: true }).waitFor()
  assert.deepEqual(outside, [])
  console.log('Passed: production SPA started, signed in, and reloaded a jury route with no non-LAN requests.')
} finally {
  await browser.close()
}
