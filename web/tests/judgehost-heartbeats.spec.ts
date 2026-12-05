import {expect,test,type Page} from '@playwright/test'
import {initialHeartbeat,nextHeartbeat} from './fixtures/judgehost-heartbeats'

test.skip(!!process.env.DJ_WEB_REAL_API,'focused MSW SSE transport and cache behavior')

async function openJury(page:Page){
 await page.clock.install({time:new Date(initialHeartbeat)})
 await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-jury'))
 await page.goto('/login')
 await expect(page.getByRole('button',{name:'登录',exact:true})).toBeVisible()
 await page.evaluate(async()=>{
  const source='/src/mocks/browser.ts',fixture='/tests/fixtures/judgehost-heartbeats.ts'
  const {worker}=await import(source)
  const {hostHandlers}=await import(fixture)
  worker.use(...hostHandlers)
 })
 await page.getByRole('link',{name:'裁判台',exact:true}).click()
 await expect(page.getByRole('status').filter({hasText:'实时事件已连接'})).toBeVisible()
}

const hostReads=(page:Page)=>page.evaluate(async()=>{
 const fixture='/tests/fixtures/judgehost-heartbeats.ts'
 return (await import(fixture)).hostReads
})

test('Judgehost heartbeats rearm local status expiration without re-reading hosts',async({page})=>{
 await openJury(page)
 await page.getByRole('link',{name:'判题节点',exact:true}).click()
 await expect(page.getByRole('status').filter({hasText:'实时事件已连接'})).toBeVisible()
 const host=page.getByRole('row').filter({hasText:'runner-fixture'})
 await expect(host).toContainText(initialHeartbeat)
 await expect(host.getByRole('cell',{name:'在线',exact:true})).toBeVisible()
 await expect(host.getByRole('cell',{name:'0 / 2',exact:true})).toBeVisible()
 const neverConnected=page.getByRole('row').filter({hasText:'never-connected'})
 await expect(neverConnected.getByRole('cell',{name:'未连接',exact:true})).toBeVisible()
 await expect(neverConnected.getByRole('cell',{name:'— / 4',exact:true})).toBeVisible()
 await expect(page.getByRole('row').filter({hasText:'disabled-fixture'}).getByRole('cell',{name:'停用',exact:true})).toBeVisible()
 const reads=await page.evaluate(async()=>{
  const fixture='/tests/fixtures/judgehost-heartbeats.ts',msw=await import(fixture)
  const reads=msw.hostReads
  msw.emitHeartbeat()
  return reads
 })
 expect(reads).toBeGreaterThan(0)
 await expect(host).toContainText(nextHeartbeat)
 await expect(page.getByRole('table').getByRole('row')).toHaveCount(4)
 await page.clock.fastForward(30_000)
 await expect(host.getByRole('cell',{name:'在线',exact:true})).toBeVisible()
 await page.clock.fastForward(15_000)
 await expect(host.getByRole('cell',{name:'心跳延迟',exact:true})).toBeVisible()
 await page.clock.fastForward(90_000)
 await expect(host.getByRole('cell',{name:'离线',exact:true})).toBeVisible()
 expect(await hostReads(page)).toBe(reads)

 await page.evaluate(async()=>{
  const fixture='/tests/fixtures/judgehost-heartbeats.ts'
  ;(await import(fixture)).emitManagement()
 })
 await page.clock.fastForward(200)
 await expect(host.getByRole('cell',{name:'0 / 3',exact:true})).toBeVisible()
 expect(await hostReads(page)).toBe(reads+1)
})

test('dashboard counts delayed enabled hosts as online until the critical deadline',async({page})=>{
 await openJury(page)
 const online=page.getByText(/^在线节点：/)
 await expect(online).toHaveText('在线节点：1')
 const reads=await hostReads(page)
 await page.clock.fastForward(30_000)
 await expect(online).toHaveText('在线节点：1')
 await page.clock.fastForward(90_000)
 await expect(online).toHaveText('在线节点：0')
 expect(await hostReads(page)).toBe(reads)
})
