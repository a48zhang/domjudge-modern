import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers a pause between page load and submission')

test('team can retry the same submission when intake resumes',async({page})=>{
 let uploads=0
 page.on('request',request=>{
  if(request.method()==='POST'&&new URL(request.url()).pathname==='/api/judging/source')uploads++
 })
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-team')
  let paused=true
  const original=window.fetch.bind(window)
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   if(paused&&request.method==='POST'&&new URL(request.url).pathname==='/api/judging/submissions'){
    paused=false
    return Response.json({error:'submissions_paused'},{status:403})
   }
   return original(input,init)
  }
 })
 await page.goto('/team')
 await page.getByRole('combobox',{name:'提交题目',exact:true}).selectOption({label:'A · 加法'})
 await page.locator('input[type=file]').setInputFiles({name:'sum.cpp',mimeType:'text/x-c++src',buffer:Buffer.from('int main(){}')})
 const submit=page.getByRole('button',{name:'提交',exact:true})
 await submit.click()
 await expect(page.getByRole('alert')).toContainText('裁判已暂停接收提交，恢复后可重试。')
 await expect(page.getByText('sum.cpp',{exact:true})).toBeVisible()
 expect(uploads).toBe(1)
 await submit.click()
 await expect(page.getByText('提交已受理。',{exact:true})).toBeVisible()
 expect(uploads).toBe(1)
})
