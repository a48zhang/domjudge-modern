import {expect,test,type Page} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'focused MSW delivery SSE cache behavior')

async function openBalloons(page:Page,holdSnapshot=false,originalWinner=false){
 await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-jury'))
 await page.goto('/login')
 await expect(page.getByRole('button',{name:'登录',exact:true})).toBeVisible()
 await page.evaluate(async ({hold,original})=>{
  const source='/src/mocks/browser.ts',fixture='/tests/fixtures/balloon-deliveries.ts'
  const {worker}=await import(source),msw=await import(fixture)
  if(hold)msw.holdNextSnapshot()
  if(original)msw.markOriginalWinner()
  worker.use(...msw.balloonHandlers)
 },{hold:holdSnapshot,original:originalWinner})
 await page.getByRole('link',{name:'裁判台',exact:true}).click()
 await page.getByRole('link',{name:'气球',exact:true}).click()
 await expect(page.getByRole('status').filter({hasText:'实时事件已连接'})).toBeVisible()
}
const counts=(page:Page)=>page.evaluate(async()=>{
 const fixture='/tests/fixtures/balloon-deliveries.ts',msw=await import(fixture)
 return {reads:msw.balloonReads,deliveries:msw.directDeliveries}
})

test('remote and local balloon delivery patch the open queue without refetching while structural changes still refresh',async({page})=>{
 await openBalloons(page)
 const table=page.getByRole('table',{name:'气球发放'})
 const order=()=>table.locator('tbody tr').evaluateAll(rows=>rows.map(row=>row.querySelector('td')?.textContent))
 await expect(table.getByText('远端发放',{exact:true})).toBeVisible()
 expect(await counts(page)).toEqual({reads:1,deliveries:0})
 await page.evaluate(async()=>{
  const fixture='/tests/fixtures/balloon-deliveries.ts'
  ;(await import(fixture)).remoteDeliver()
 })
 await expect(table.getByText('远端发放',{exact:true})).toHaveCount(0)
 await page.getByRole('checkbox',{name:'显示已发放'}).check()
 expect(await order()).toEqual(['本机发放','较早已发放','远端发放'])
 await table.getByRole('row').filter({hasText:'本机发放'}).getByRole('button',{name:'标记发放'}).click()
 await expect(table.getByRole('row').filter({hasText:'本机发放'}).getByText('已发放')).toBeVisible()
 expect(await order()).toEqual(['较早已发放','远端发放','本机发放'])
 await page.waitForTimeout(200) // allow any accidental coalesced invalidation to be observed
 expect(await counts(page)).toEqual({reads:1,deliveries:1})

 await page.evaluate(async()=>{
  const fixture='/tests/fixtures/balloon-deliveries.ts'
  ;(await import(fixture)).mixedUpdate()
 })
 await expect(table.getByText('新增待发',{exact:true})).toBeVisible()
 expect(await order()).toEqual(['新增待发','较早已发放','远端发放','本机发放'])
 expect(await counts(page)).toEqual({reads:2,deliveries:1})
})

test('an in-flight initial balloon snapshot retains a delivery already received over SSE',async({page})=>{
 await openBalloons(page,true)
 await expect.poll(async()=>(await counts(page)).reads).toBe(1)
 await page.evaluate(async()=>{
  const fixture='/tests/fixtures/balloon-deliveries.ts'
  ;(await import(fixture)).remoteDeliver()
 })
 // The fixture is holding the selected snapshot while the browser consumes the stream frame.
 await page.waitForTimeout(100)
 await page.getByRole('checkbox',{name:'显示已发放'}).check()
 await page.evaluate(async()=>{
  const fixture='/tests/fixtures/balloon-deliveries.ts'
  ;(await import(fixture)).resumeSnapshot()
 })
 const row=page.getByRole('row').filter({hasText:'远端发放'})
 await expect(row.getByText('已发放',{exact:true})).toBeVisible()
 expect(await counts(page)).toEqual({reads:1,deliveries:0})
})

test('late judging appends the earlier solve and transfers the first-solve marker without a GET',async({page})=>{
 await openBalloons(page,false,true)
 const table=page.getByRole('table',{name:'气球发放'})
 const original=table.getByRole('row').filter({hasText:'远端发放'})
 await expect(original.getByText('一血')).toBeVisible()
 expect(await counts(page)).toEqual({reads:1,deliveries:0})
 await page.evaluate(async()=>{
  const fixture='/tests/fixtures/balloon-deliveries.ts'
  ;(await import(fixture)).publishLateJudgment()
 })
 await expect(table.getByRole('row').filter({hasText:'较早提交'}).getByText('一血')).toBeVisible()
 await expect(original.getByText('一血')).toHaveCount(0)
 await expect(table.getByText('一血')).toHaveCount(1)
 await page.waitForTimeout(200)
 expect(await counts(page)).toEqual({reads:1,deliveries:0})
})
