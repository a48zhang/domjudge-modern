import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers matrix rendering and drilldown')

test('jury reads transition counts and opens the exact staged candidate',async({page})=>{
 const id='019441d4-0000-7000-8000-000000000080'
 const submission='019441d4-0000-7000-8000-000000000081'
 const candidate='019441d4-0000-7000-8000-000000000091'
 const fixture={id,reason:'更新判题',status:'pending',items:[
  {submission_id:submission,judging_id:candidate,old_verdict:'WA',new_verdict:'AC',status:'done'},
  {submission_id:'second',judging_id:'other-changed',old_verdict:'WA',new_verdict:'AC',status:'done'},
  {submission_id:'unchanged',judging_id:'same',old_verdict:'AC',new_verdict:'AC',status:'done'},
  {submission_id:'still-running',judging_id:'pending',old_verdict:'WA',new_verdict:null,status:'running'},
 ]}
 await page.addInitScript(data=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const url=input instanceof Request?input.url:String(input)
   return new URL(url,location.href).pathname==='/api/judging/rejudgings/'+data.id
    ?Promise.resolve(Response.json(data)):fetchOriginal(input,init)
  }
 },fixture)
 await page.goto('/jury/rejudgings/'+id)
 await expect(page.getByText('已完成 3 / 4',{exact:true})).toBeVisible()
 const matrix=page.getByRole('table',{name:'重判判定差异矩阵'})
 const changed=matrix.getByRole('button',{name:'WA → AC，2 项，判定变化',exact:true})
 await expect(changed).toHaveText('2')
 await expect(changed).toHaveCSS('background-color',/(?!transparent).+/)
 const same=matrix.getByRole('button',{name:'AC → AC，1 项',exact:true})
 await expect(same).toBeVisible()
 expect(await same.evaluate(el=>getComputedStyle(el).backgroundColor)).not.toBe(await changed.evaluate(el=>getComputedStyle(el).backgroundColor))
 await expect(matrix.getByRole('button',{name:'WA → 未完成，1 项',exact:true})).toBeVisible()
 await changed.click()
 await expect(changed).toHaveAttribute('aria-pressed','true')
 const details=page.getByRole('table',{name:'重判候选判定'})
 await expect(details.getByRole('row')).toHaveCount(3)
 await expect(details.getByRole('link',{name:submission})).toHaveAttribute('href',`/jury/submissions/${submission}?judging_id=${candidate}`)
 await page.getByRole('button',{name:'清除筛选'}).click()
 await expect(details.getByRole('row')).toHaveCount(5)
 await expect(changed).toHaveAttribute('aria-pressed','false')
})

test('jury creates batches with all selected conditions and shows evaluated count',async({page})=>{
 const contest='019441d4-0000-7000-8000-000000000001'
 const problem='019441d4-0000-7000-8000-000000000002'
 const team='019441d4-0000-7000-8000-000000000006'
 const language='019441d4-0000-7000-8000-000000000003'
 const host='019441d4-0000-7000-8000-000000000040'
 await page.addInitScript(({contest,team,host})=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=async(input,init)=>{
   const request=new Request(input,init)
   const path=new URL(request.url).pathname
   if(path==='/api/contests/'+contest+'/teams')return Response.json([{id:team,name:'演示队'}])
   if(path==='/api/judging/hosts')return Response.json([{id:host,hostname:'Judgehost A'}])
   if(path==='/api/judging/rejudgings'){
    if(request.method==='POST'){
     const data=await request.json()
     sessionStorage.setItem('fixture.rejudging.body',JSON.stringify(data))
     return Response.json({}, {status:201})
    }
    return Response.json([{id:contest,reason:'现有重判',status:'pending',finished_count:2,judging_count:5}])
   }
   return fetchOriginal(input,init)
  }
 },{contest,team,host})
 await page.goto('/jury/rejudgings')
 await expect(page.getByText('已完成 2 / 5',{exact:true})).toBeVisible()
 await page.getByRole('textbox',{name:'重判原因'}).fill('裁判重判')
 await page.getByRole('textbox',{name:'题目 ID'}).fill(problem)
 const create=page.getByRole('button',{name:'创建',exact:true})
 const posted=()=>page.evaluate(()=>JSON.parse(sessionStorage.getItem('fixture.rejudging.body')??'null'))
 await create.click()
 await expect.poll(posted).toEqual({reason:'裁判重判',filter:{contest_id:contest,problem_id:problem},auto_apply:false,repeat_count:1})
 await page.getByRole('combobox',{name:'队伍',exact:true}).selectOption({label:'演示队'})
 await page.getByRole('combobox',{name:'语言',exact:true}).selectOption({label:'C++'})
 await page.getByRole('combobox',{name:'原判定',exact:true}).selectOption('WA')
 await page.getByRole('combobox',{name:'判题节点',exact:true}).selectOption({label:'Judgehost A'})
 await create.click()
 await expect.poll(posted).toEqual({reason:'裁判重判',filter:{contest_id:contest,problem_id:problem,team_id:team,language_id:language,verdict:'WA',judgehost_id:host},auto_apply:false,repeat_count:1})
})
