import {test,expect,type Page} from '@playwright/test'
import {BOARD_SIZE,SUBMISSIONS_SIZE,submissionId} from './fixtures/scale-views'

test.skip(!!process.env.DJ_WEB_REAL_API,'typed MSW scale data uses real Chromium and app routes')

async function startFixture(page:Page,jury=false){
 if(jury)await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-jury'))
 await page.goto('/login')
 await expect(page.getByRole('button',{name:'登录',exact:true})).toBeVisible()
 await page.evaluate(async()=>{
  const msw='/src/mocks/browser.ts',scale='/tests/fixtures/scale-views.ts'
  const {worker}=await import(msw)
  const {scaleHandlers}=await import(scale)
  worker.use(...scaleHandlers)
 })
}

test('public scoreboard continuously scrolls 1250 teams with a bounded row DOM',async({page})=>{
 await startFixture(page)
 await page.getByRole('link',{name:'公榜',exact:true}).click()
 const board=page.getByRole('table',{name:'比赛榜单'})
 const first=board.getByText('规模队伍 1',{exact:true})
 const last=board.getByText(`规模队伍 ${BOARD_SIZE}`,{exact:true})
 const rowCount=board.locator('tbody tr[aria-rowindex]')
 await expect(first).toBeInViewport()
 await expect(last).toHaveCount(0)
 expect(await rowCount.count()).toBeLessThan(70)
 await board.locator('..').evaluate(node=>node.scrollTo(0,node.scrollHeight))
 await expect(last).toBeInViewport()
 await expect(first).toHaveCount(0)
 expect(await rowCount.count()).toBeLessThan(70)
 expect(await last.locator('..').getAttribute('aria-rowindex')).toBe(String(BOARD_SIZE+1))
})

test('jury continuously scrolls 10000 cursor-paged submissions with a bounded DOM',async({page})=>{
 test.setTimeout(120_000)
 await startFixture(page,true)
 await page.getByRole('link',{name:'裁判台',exact:true}).click()
 await page.getByRole('navigation',{name:'裁判导航'}).getByRole('link',{name:'提交',exact:true}).click()
 const table=page.getByRole('table',{name:'裁判提交列表'})
 const viewport=table.locator('..')
 const first=table.getByTitle(submissionId(1),{exact:true})
 const row=(index:number)=>table.getByTitle(submissionId(index),{exact:true})
 const count=(loaded:number)=>page.getByText(`已加载 ${loaded} 条提交${loaded===SUBMISSIONS_SIZE?'，已到末尾':''}`,{exact:true})
 const toEnd=()=>viewport.evaluate(node=>node.scrollTo(0,node.scrollHeight))
 await expect(first).toBeInViewport()
 await expect(count(50)).toBeVisible()
 await expect(row(51)).toHaveCount(0)
 expect(await table.locator('tbody tr:not([aria-hidden])').count()).toBeLessThan(50)
 await toEnd()
 await expect(count(100)).toBeVisible()
 await expect(row(50)).toBeInViewport()
 await expect(first).toHaveCount(0)
 await viewport.evaluate(node=>node.scrollBy(0,90))
 await expect(row(51)).toBeInViewport()
 for(let loaded=150;loaded<=SUBMISSIONS_SIZE;loaded+=50){
  await toEnd()
  await expect(count(loaded)).toBeVisible()
 }
 await toEnd()
 await expect(row(SUBMISSIONS_SIZE)).toBeInViewport()
 expect(await table.locator('tbody tr:not([aria-hidden])').count()).toBeLessThan(50)
 const cursors=await page.evaluate(async()=>{
  const file='/tests/fixtures/scale-views.ts',scale=await import(file)
  const cursors=scale.submissionRequests.flatMap((request:{cursor:string|null})=>request.cursor?[request.cursor]:[])
  scale.changeLatestVerdict()
  return cursors
 })
 expect(new Set(cursors).size).toBe(199)
 await viewport.evaluate(node=>node.scrollTo(0,0))
 await expect(first.locator('xpath=ancestor::tr')).toContainText('WA')
 expect(await page.evaluate(async()=>{
  const file='/tests/fixtures/scale-views.ts',scale=await import(file)
  return scale.submissionRequests.flatMap((request:{cursor:string|null})=>request.cursor?[request.cursor]:[])
 })).toEqual(cursors)
 await page.getByRole('combobox',{name:'判定',exact:true}).selectOption('WA')
 await expect(page.getByText('已加载 1 条提交，已到末尾',{exact:true})).toBeVisible()
 await expect(row(2)).toHaveCount(0)
 await page.getByRole('button',{name:'刷新提交列表',exact:true}).click()
 await expect(first).toBeInViewport()
})
