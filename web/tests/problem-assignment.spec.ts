import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'deterministic contest assignment fixture')

test('jury assigns a library problem and edits all of its contest settings',async({page})=>{
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const original=window.fetch.bind(window)
  const contest={id:'contest-1',name:'分配测试赛',lifecycle:'draft'}
  const library={id:'problem-1',name:'数列',external_id:'seq',visibility:'private'}
  let row:Record<string,unknown>|undefined
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   const answer=(data:unknown)=>Promise.resolve(Response.json(data))
   if(path==='/api/identity/me')return answer({user_id:'jury',roles:['jury']})
   if(path==='/api/contests')return answer([contest])
   if(path==='/api/problems')return answer([library])
   if(path==='/api/contests/contest-1/problems'){
    if(request.method==='PUT')return request.json().then(body=>{
     row={...body,id:library.id,label:body.short_name,name:library.name,contest_id:contest.id}
     document.body.dataset.latestAssignment=JSON.stringify(body)
     return Response.json(row)
    })
    return answer(row?[row]:[])
   }
   return original(input,init)
  }
 })
 await page.goto('/jury/contests')
 await expect(page.getByText('尚未分配题目。')).toBeVisible()
 await page.getByLabel('题库题目').selectOption('problem-1')
 await page.getByLabel('题号',{exact:true}).fill('B')
 await page.getByLabel('顺序',{exact:true}).fill('2')
 await page.getByLabel('题目颜色').fill('#f08001')
 await page.getByLabel('分值',{exact:true}).fill('50')
 await page.getByLabel('评测模式').selectOption('lazy')
 await page.getByRole('button',{name:'保存赛事题目'}).click()
 const row=page.getByRole('table',{name:'已分配题目'}).getByRole('row').filter({hasText:'数列'})
 await expect(row).toContainText('B')
 await page.getByRole('button',{name:'编辑题目 数列'}).click()
 await expect(page.getByLabel('题目颜色')).toHaveValue('#f08001')
 await expect(page.getByLabel('顺序',{exact:true})).toHaveValue('2')
 await expect(page.getByLabel('分值',{exact:true})).toHaveValue('50')
 await expect(page.getByLabel('评测模式')).toHaveValue('lazy')
 await page.getByLabel('题号',{exact:true}).fill('C')
 await page.getByLabel('题目颜色').fill('')
 await page.getByLabel('评测模式').selectOption('full')
 await page.getByRole('button',{name:'保存赛事题目'}).click()
 await expect(row).toContainText('C')
 expect(JSON.parse((await page.locator('body').getAttribute('data-latest-assignment'))!)).toEqual({
  problem_id:'problem-1',short_name:'C',ordinal:2,color:null,points:50,lazy_eval_override:false,
 })
})
