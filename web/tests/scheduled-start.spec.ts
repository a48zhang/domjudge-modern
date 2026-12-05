import {test,expect} from '@playwright/test'
const contestId='019441d4-0000-7000-8000-000000000001'

test.skip(!!process.env.DJ_WEB_REAL_API,'mock-only coverage')

test('Team submission opens on time and stays available for late receipts',async({page})=>{
 const start=Date.now()+60_000,end=start+60_000
 await page.clock.install()
 await page.addInitScript(({id,start,end})=>{
  const original=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const req=input instanceof Request?input:new Request(new URL(input,location.href),init)
   if(new URL(req.url).pathname!=='/api/contests')return original(input,init)
   return Promise.resolve(Response.json([{id,name:'定时赛',lifecycle:'active',public:true,
    start_time:new Date(start).toISOString(),start_time_enabled:true,end_time:new Date(end).toISOString(),
    allow_submit:Date.now()>=start}]))
  }
 },{id:contestId,start,end})
 const fetches:string[]=[]
 page.on('request',request=>{
  if(new URL(request.url()).pathname===`/api/contests/${contestId}/problems`)fetches.push(request.url())
 })
 await page.goto('/login')
 await page.getByRole('textbox',{name:'用户名'}).fill('team')
 await page.getByLabel('密码').fill('demo')
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await expect(page).toHaveURL(/\/team$/)
 const problem=page.getByRole('combobox',{name:'提交题目',exact:true})
 const submit=page.getByRole('button',{name:'提交',exact:true})
 await expect(problem).toBeDisabled()
 expect(fetches).toHaveLength(0)

 await page.clock.fastForward(60_500)
 await expect(problem).toBeEnabled()
 await problem.selectOption({label:'A · 加法'})
 await page.locator('input[type=file]').setInputFiles({name:'draft.cpp',mimeType:'text/x-c++src',buffer:Buffer.from('int main() {}')})
 await expect(submit).toBeEnabled()

 await page.clock.fastForward(60_500)
 await expect(submit).toBeEnabled()
 await expect(page.getByText('draft.cpp')).toBeVisible()
})
