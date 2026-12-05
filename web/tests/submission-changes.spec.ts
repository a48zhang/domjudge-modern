import {expect,test} from '@playwright/test'
import {submissionId} from './fixtures/jury-submission-changes'

test.skip(!!process.env.DJ_WEB_REAL_API,'focused MSW SSE cache behavior verified in Chromium')

test('effective judgement patches an old page without refetching or moving its cursor',async({page})=>{
 await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-jury'))
 await page.goto('/login')
 await expect(page.getByRole('button',{name:'登录',exact:true})).toBeVisible()
 await page.evaluate(async()=>{
  const mock='/src/mocks/browser.ts',fixture='/tests/fixtures/jury-submission-changes.ts'
  const {worker}=await import(mock)
  worker.use(...(await import(fixture)).handlers)
 })
 await page.getByRole('link',{name:'裁判台',exact:true}).click()
 await page.getByRole('navigation',{name:'裁判导航'}).getByRole('link',{name:'提交',exact:true}).click()
 await expect(page.getByRole('status').filter({hasText:'实时事件已连接'})).toBeVisible()
 const table=page.getByRole('table',{name:'裁判提交列表'})
 const viewport=table.locator('..')
 const row=(rank:number)=>table.getByTitle(submissionId(rank),{exact:true}).locator('xpath=ancestor::tr')
 const toEnd=()=>viewport.evaluate(node=>node.scrollTo(0,node.scrollHeight))
 const showOldRows=async()=>{
  await expect(page.getByText('已加载 50 条提交',{exact:true})).toBeVisible()
  await toEnd()
  await expect(page.getByText('已加载 100 条提交',{exact:true})).toBeVisible()
  await viewport.evaluate(node=>node.scrollTo(0,42*54))
 }
 const records=()=>page.evaluate(async()=>{
  const fixture='/tests/fixtures/jury-submission-changes.ts'
  return (await import(fixture)).reads
 })
 const change=(rank:number)=>page.evaluate(async rank=>{
  const fixture='/tests/fixtures/jury-submission-changes.ts'
  ;(await import(fixture)).finish(rank)
 },rank)

 await showOldRows()
 await expect(row(60)).toBeInViewport()
 await expect(row(60)).toContainText('pending')
 const before=await records()
 expect(before).toEqual([{cursor:null,status:null},{cursor:submissionId(50),status:null}])
 const anchor=await row(60).getAttribute('aria-rowindex')
 const scroll=await viewport.evaluate(node=>node.scrollTop)
 await change(60)
 await expect(row(60)).toContainText('AC')
 await expect(row(60)).toHaveAttribute('aria-rowindex',anchor!)
 expect(await viewport.evaluate(node=>node.scrollTop)).toBe(scroll)
 await page.waitForTimeout(200) // flush the existing invalidation debounce before checking network.
 expect(await records()).toEqual(before)
 await toEnd()
 await expect(page.getByText('已加载 130 条提交，已到末尾',{exact:true})).toBeVisible()
 expect((await records()).at(-1)).toEqual({cursor:submissionId(100),status:null})

 await page.getByRole('combobox',{name:'评测状态',exact:true}).selectOption('pending')
 await showOldRows()
 await expect(row(61)).toBeInViewport()
 const filteredReads=await records()
 await change(61)
 await expect(row(61)).toHaveCount(0)
 await expect(page.getByText('已加载 99 条提交',{exact:true})).toBeVisible()
 await page.waitForTimeout(200)
 expect(await records()).toEqual(filteredReads)
})
