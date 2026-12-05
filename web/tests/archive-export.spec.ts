import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers archive profile requests and download opt-in')

test('contest source inclusion is unchecked by default and applies to one export',async({page})=>{
 const searches:string[]=[]
 await page.exposeBinding('archiveQuery',(_source,search:string)=>{searches.push(search)})
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  const hooks=window as Window&{archiveQuery:(search:string)=>Promise<void>}
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const url=new URL(request.url)
   if(/^\/api\/judging\/contests\/[^/]+\/sample-details$/.test(url.pathname))return Response.json({team_sample_details:false})
   if(/^\/api\/contests\/[^/]+\/archive$/.test(url.pathname)&&request.method==='GET'){
    if(request.headers.get('authorization')!=='Bearer test-jury')return new Response(null,{status:403})
    await hooks.archiveQuery(url.search)
    return new Response(new Uint8Array([80,75,5,6,...Array(18).fill(0)]),{headers:{'Content-Type':'application/zip'}})
   }
   return fetchOriginal(input,init)
  }
 })
 await page.goto('/jury/contests')
 const option=page.getByRole('checkbox',{name:'包含提交源码',exact:true})
 const download=page.getByRole('button',{name:'导出当前比赛',exact:true})
 async function exportArchive(){
  const pending=page.waitForEvent('download')
  await download.click()
  expect((await pending).suggestedFilename()).toMatch(/^contest-[\w-]+\.zip$/)
 }
 await expect(option).not.toBeChecked()
 await exportArchive()
 expect(searches).toEqual([''])
 await option.check()
 await exportArchive()
 expect(searches).toEqual(['','?include_sources=true'])
 await expect(option).not.toBeChecked()
 await exportArchive()
 expect(searches).toEqual(['','?include_sources=true',''])
})

test('contest archive keeps setup as default and explicitly imports a read-only history profile',async({page})=>{
 const searches:string[]=[]
 await page.exposeBinding('archiveImportQuery',(_source,search:string)=>{searches.push(search)})
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  const hooks=window as Window&{archiveImportQuery:(search:string)=>Promise<void>}
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const url=new URL(request.url)
   if(/^\/api\/judging\/contests\/[^/]+\/sample-details$/.test(url.pathname))return Response.json({team_sample_details:false})
   if(url.pathname==='/api/contests/archive'&&request.method==='POST'){
    const bytes=new Uint8Array(await request.arrayBuffer())
    if(request.headers.get('authorization')!=='Bearer test-jury'||request.headers.get('content-type')!=='application/zip'||bytes[0]!==80||bytes[1]!==75)
     return Response.json({message:'invalid archive upload'},{status:400})
    await hooks.archiveImportQuery(url.search)
    const common={
     contest_id:'019441d4-0000-7000-8000-000000000091',external_id:url.searchParams.get('external_id'),
     organizations:1,groups:2,teams:3,problems:4,unlinked_problems:['unlinked-a'],
    }
    if(url.searchParams.get('profile')==='history')return Response.json({
     ...common,profile:'history',history:{source_contest_id:'original-fixture',submissions:7,judgements:6,runs:5,clarifications:2,embedded_sources:0},
    },{status:201})
    return Response.json({...common,profile:'setup',unapplied_entries:['event-feed.ndjson']},{status:201})
   }
   return fetchOriginal(input,init)
  }
 })
 await page.goto('/jury/contests')
 const profile=page.getByRole('combobox',{name:'导入内容'})
 const external=page.getByRole('textbox',{name:'覆盖外部赛事 ID'})
 const submit=page.getByRole('button',{name:'导入',exact:true})
 await expect(profile).toHaveValue('setup')
 await page.getByLabel('归档 ZIP').setInputFiles({name:'fixture.zip',mimeType:'application/zip',buffer:Buffer.from('504b0506000000000000000000000000000000000000','hex')})
 await external.fill('fixture-setup')
 await submit.click()
 await expect(page.getByText(/比赛配置已导入。外部赛事 ID：fixture-setup/)).toContainText('队伍 3 支')
 await expect(page.getByText('未关联题目：unlinked-a。',{exact:true})).toBeVisible()
 await expect(page.getByText('未导入的归档项：event-feed.ndjson。',{exact:true})).toBeVisible()
 await profile.selectOption('history')
 await expect(page.getByText(/作为只读历史导入.*不重新判题/)).toBeVisible()
 await external.fill('fixture-history')
 await submit.click()
 await expect(page.getByText(/历史比赛已导入。外部赛事 ID：fixture-history/)).toBeVisible()
 await expect(page.getByText('提交 7 份，裁决 6 条，测试点结果 5 条，澄清 2 条，内嵌源码 0 份。',{exact:true})).toBeVisible()
 expect(searches).toEqual(['?external_id=fixture-setup','?external_id=fixture-history&profile=history'])
})
