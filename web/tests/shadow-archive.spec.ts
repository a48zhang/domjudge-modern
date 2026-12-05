import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers Shadow comparisons and multipart transport')

test('jury compares NDJSON and CCS ZIP using one mapping without importing the archive',async({page})=>{
 const localSubmission='019441d4-0000-7000-8000-000000000081'
 const localTeam='019441d4-0000-7000-8000-000000000082'
 const mapping={submission_ids:{remoteSub:localSubmission},team_ids:{remoteTeam:localTeam}}
 const feed='{"type":"judgements","data":{}}\n'
 const archiveResult:components['schemas']['ShadowDiff']={
  verdicts:[{external_submission_id:'archive-submission',local_submission_id:localSubmission,external_present:true,local_present:true,external_verdict:'WA',local_verdict:'AC'}],
  scores:[{external_team_id:'archive-team',local_team_id:localTeam,external_rank:2,local_rank:1,external_solved:2,local_solved:3,external_penalty:41,local_penalty:12}],
 }
 await page.addInitScript(fixture=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   const failure=(message:string)=>Response.json({message},{status:400})
   if(path==='/api/contests/archive')return failure('wrong action: archive import')
   if(request.method==='POST'&&/^\/api\/contests\/[^/]+\/shadow-differences(?:\/archive)?$/.test(path)){
    if(request.headers.get('authorization')!=='Bearer test-jury')return failure('missing staff token')
    if(path.endsWith('/archive')){
     if(!request.headers.get('content-type')?.startsWith('multipart/form-data; boundary='))return failure('missing multipart boundary')
     const form=await request.formData()
     const archive=form.get('archive')
     if(!(archive instanceof File)||archive.name!=='external.zip'||archive.type!=='application/zip')return failure('wrong archive')
     const bytes=new Uint8Array(await archive.arrayBuffer())
     if(bytes[0]!==0x50||bytes[1]!==0x4b)return failure('archive did not contain the selected ZIP bytes')
     if(form.get('mapping')!==JSON.stringify(fixture.mapping))return failure('wrong archive mapping')
     return Response.json(fixture.archiveResult)
    }
    const body=await request.json()
    if(body.event_feed!==fixture.feed||JSON.stringify(body.submission_ids)!==JSON.stringify(fixture.mapping.submission_ids))return failure('wrong feed mapping')
    return Response.json({...fixture.archiveResult,verdicts:fixture.archiveResult.verdicts.map(row=>({...row,external_submission_id:'feed-submission'}))})
   }
   return fetchOriginal(input,init)
  }
 },{archiveResult,mapping,feed})
 await page.goto('/jury/shadow-differences')
 await page.getByLabel('提交及队伍 ID 映射 JSON').setInputFiles({name:'mapping.json',mimeType:'application/json',buffer:Buffer.from(JSON.stringify(mapping))})
 await page.getByLabel('外部 Event Feed NDJSON').setInputFiles({name:'events.ndjson',mimeType:'text/plain',buffer:Buffer.from(feed)})
 await page.getByRole('button',{name:'计算差异'}).click()
 await expect(page.getByText('feed-submission',{exact:true})).toBeVisible()
 await page.getByRole('combobox',{name:'对比数据源'}).selectOption('archive')
 const compare=page.getByRole('button',{name:'计算差异'})
 await expect(compare).toBeDisabled()
 await page.getByLabel('外部 CCS 归档 ZIP').setInputFiles({
  name:'external.zip',mimeType:'application/zip',buffer:Buffer.from('504b0506000000000000000000000000000000000000','hex'),
 })
 await compare.click()
 await expect(page.getByText('archive-submission',{exact:true})).toBeVisible()
 await expect(page.getByText('feed-submission',{exact:true})).toHaveCount(0)
 await expect(page.getByRole('row').filter({hasText:'archive-team'})).toContainText('41 / 12')
 await expect(page.getByRole('row').filter({hasText:'archive-submission'})).toContainText('WA')
})

test('live IOI Shadow compares numeric scores and distinguishes a missing local row from zero',async({page})=>{
 const team='019441d4-0000-7000-8000-000000000082'
 const result:components['schemas']['ShadowDiff']={
  verdicts:[],
  scores:[
   {external_team_id:'scored-team',local_team_id:team,external_rank:2,local_rank:4,external_score:31.125,local_score:22.5},
   {external_team_id:'absent-team',local_team_id:'019441d4-0000-7000-8000-000000000083',external_rank:3,local_rank:null,external_score:10.25,local_score:null},
   {external_team_id:'zero-team',local_team_id:'019441d4-0000-7000-8000-000000000084',external_rank:5,local_rank:7,external_score:5.5,local_score:0},
  ],
 }
 await page.addInitScript(scoreDiff=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   if(/^\/api\/contests\/[^/]+\/shadow-live$/.test(new URL(request.url).pathname)&&request.method==='POST'){
    const body=await request.json()
    if(request.headers.get('authorization')!=='Bearer test-jury'||body.external_contest!=='test-ioi')
     return Response.json({message:'Invalid live score request'},{status:400})
    return new Response(`event: diff\ndata: ${JSON.stringify(scoreDiff)}\n\n`,{headers:{'Content-Type':'text/event-stream'}})
   }
   return fetchOriginal(input,init)
  }
 },result)
 await page.goto('/jury/shadow-differences')
 await page.getByLabel('提交及队伍 ID 映射 JSON').setInputFiles({name:'mapping.json',mimeType:'application/json',buffer:Buffer.from('{"submission_ids":{},"team_ids":{}}')})
 await page.getByRole('textbox',{name:'上游赛事 ID'}).fill('test-ioi')
 await page.getByRole('button',{name:'连接已配置的上游'}).click()
 const table=page.getByRole('table',{name:'分数制榜单差异',exact:true})
 await expect(table.getByRole('columnheader',{name:'分数（外部 / 本地）'})).toBeVisible()
 await expect(table.getByRole('row').filter({hasText:'scored-team'})).toContainText('31.125 / 22.5')
 await expect(table.getByRole('row').filter({hasText:'scored-team'})).toContainText('2 / 4')
 await expect(table.getByRole('row').filter({hasText:'absent-team'})).toContainText('10.25 / —')
 await expect(table.getByRole('row').filter({hasText:'zero-team'})).toContainText('5.5 / 0')
 await expect(page.getByRole('columnheader',{name:/解题数|罚时/})).toHaveCount(0)
})
