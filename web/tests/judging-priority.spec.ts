import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers admin priority controls and the exact judging ID')

test('only admin can update the active judging queue priority',async({page})=>{
 const ids={
  submission:'019441d4-0000-7000-8000-000000000080',
  active:'019441d4-0000-7000-8000-000000000081',
  historical:'019441d4-0000-7000-8000-000000000082',
 }
 const detail:components['schemas']['SubmissionDetail']={
  id:ids.submission,active_judging_id:ids.active,judging_id:ids.active,status:'running',created_at:'2026-12-03T10:00:00Z',files_manifest:[],
  language_id:ids.historical,problem_id:ids.historical,problem_version_id:ids.historical,user_id:ids.historical,valid:true,scope_type:'contest',runs:[],sample_details_enabled:false,
 }
 await page.addInitScript(fixture=>{
  const jury=new URL(location.href).searchParams.has('jury')
  sessionStorage.setItem('domjudge.access',jury?'test-jury':'test-admin')
  const fetchOriginal=window.fetch.bind(window)
  let changes=0
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const url=new URL(request.url)
   if(url.pathname==='/api/identity/me'&&!jury)return Response.json({user_id:'administrator',roles:['admin']})
   if(url.pathname==='/api/judging/submissions/'+fixture.ids.submission)return Response.json({
    ...fixture.detail,judging_id:url.searchParams.get('judging_id')??fixture.ids.active,
   })
   if(url.pathname.startsWith('/api/judging/jobs/')&&request.method==='PATCH'){
    if(url.pathname!=='/api/judging/jobs/'+fixture.ids.active+'/priority'||request.headers.get('authorization')!=='Bearer test-admin')
     return Response.json({message:'wrong job target or role'},{status:400})
    const body=await request.json()
    const expected=changes++===0?'high':'low'
    if(body.priority!==expected||Object.keys(body).length!==1)return Response.json({message:'wrong priority'},{status:400})
    return new Response(null,{status:expected==='high'?204:404})
   }
   return fetchOriginal(input,init)
  }
 },{ids,detail})
 const path='/jury/submissions/'+ids.submission
 const priority=page.getByRole('combobox',{name:'设置队列优先级',exact:true})
 await page.goto(path+'?judging_id='+ids.historical)
 await expect(page.getByText('重判或历史结果',{exact:true})).toBeVisible()
 await expect(priority).toHaveCount(0)
 await page.goto(path+'?jury')
 await expect(page.getByRole('heading',{name:ids.submission,exact:true})).toBeVisible()
 await expect(priority).toHaveCount(0)
 await page.goto(path+'?judging_id='+ids.active)
 await expect(page.getByText('当前判定',{exact:true})).toBeVisible()
 await expect(priority).toHaveValue('')
 const apply=page.getByRole('button',{name:'应用优先级',exact:true})
 await expect(apply).toBeDisabled()
 await priority.selectOption('high')
 await apply.click()
 await expect(page.getByText('队列优先级已设为「高」。',{exact:true})).toBeVisible()
 await expect(priority).toHaveValue('')
 await priority.selectOption('low')
 await apply.click()
 await expect(page.getByText('该判定已无待调度任务。',{exact:true})).toBeVisible()
 await expect(priority).toHaveCount(0)
})
