import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers server entry-point decisions')

test('Java entry-point correction reuses the selected source; a driver still permits a blank entry',async({page})=>{
 let uploads=0
 page.on('request',request=>{
  if(request.method()==='POST'&&new URL(request.url()).pathname==='/api/judging/source')uploads++
 })
 await page.addInitScript(()=>{
  const contest='019441d4-0000-7000-8000-000000000001'
  const driver='019441d4-0000-7000-8000-000000000002'
  const standalone='019441d4-0000-7000-8000-000000000099'
  const java='019441d4-0000-7000-8000-000000000098'
  sessionStorage.setItem('domjudge.access','test-team')
  const original=window.fetch.bind(window)
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/problems/languages')
    return Response.json([{id:java,name:'Java',extensions:['java'],allow_submit:true,entry_point_required:true}])
   if(path===`/api/contests/${contest}/problems`)
    return Response.json([{id:driver,problem_id:driver,label:'A',name:'函数题'},{id:standalone,problem_id:standalone,label:'B',name:'独立程序'}])
   if(path==='/api/judging/submissions'&&request.method==='POST'){
    const body=await request.clone().json()
    if(body.language_id!==java||(body.problem_id===driver&&'entry_point' in body))
     return Response.json({error:'unexpected_submission'},{status:400})
    if(body.problem_id===standalone&&body.entry_point!=='Solution')return Response.json({error:'entry_point_required'},{status:400})
   }
   return original(input,init)
  }
 })
 await page.goto('/team')
 const problem=page.getByRole('combobox',{name:'提交题目',exact:true})
 await problem.selectOption({label:'B · 独立程序'})
 const source=page.locator('input[type=file]')
 const file={name:'Solution.java',mimeType:'text/x-java',buffer:Buffer.from('class Solution {}')}
 const entry=page.getByLabel('入口点',{exact:true})
 await source.setInputFiles(file)
 await expect(page.getByRole('combobox',{name:'语言',exact:true}).locator('option:checked')).toHaveText('Java')
 await expect(entry).toHaveValue('')
 const submit=page.getByRole('button',{name:'提交',exact:true})
 await submit.click()
 await expect(page.getByRole('alert')).toContainText('这道题需要填写入口点。')
 expect(uploads).toBe(1)
 await entry.fill('Solution')
 await submit.click()
 await expect(page.getByText('提交已受理。',{exact:true})).toBeVisible()
 expect(uploads).toBe(1)
 await problem.selectOption({label:'A · 函数题'})
 await entry.fill('')
 await source.setInputFiles(file)
 await submit.click()
 await expect(page.getByText('提交已受理。',{exact:true})).toBeVisible()
 expect(uploads).toBe(2)
})
