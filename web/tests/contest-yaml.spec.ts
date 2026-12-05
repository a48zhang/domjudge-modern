import {readFile} from 'node:fs/promises'
import {expect,test} from '@playwright/test'

test('jury exports the edited contest and imports its configuration under a new external ID',async({page})=>{
 test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers browser YAML transfer and selected contest')
 const selected='019441d4-0000-7000-8000-000000000020'
 const edited='019441d4-0000-7000-8000-000000000021'
 const imported='019441d4-0000-7000-8000-000000000022'
 const yaml='id: finals\nname: 决赛配置\nx-domjudge:\n  submission_enabled: false\n'
 await page.addInitScript(({selected,edited,imported,yaml})=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  sessionStorage.setItem('domjudge.contest',selected)
  const original=window.fetch.bind(window)
  const common={lifecycle:'draft',removed_intervals:[],penalty_time:20,scoring_mode:'icpc',public:false,start_time_enabled:false}
  const contests=[
   {...common,id:selected,name:'当前比赛 A',external_id:'a',submission_enabled:true},
   {...common,id:edited,name:'编辑比赛 B',external_id:'finals',submission_enabled:false},
  ]
  window.fetch=async(input,init)=>{
   const req=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(req.url).pathname
   if(path==='/api/contests'&&req.method==='GET')return Response.json(contests)
   if(path===`/api/judging/contests/${selected}/sample-details`)return Response.json({team_sample_details:false})
   if(!/^\/api\/contests\/(?:[^/]+\/)?contest\.yaml$/.test(path))return original(input,init)
   if(req.headers.get('authorization')!=='Bearer test-jury')return new Response(null,{status:403})
   if(req.method==='GET'){
    return path===`/api/contests/${edited}/contest.yaml`?new Response(yaml,{headers:{'Content-Type':'application/yaml'}}):new Response(null,{status:404})
   }
   if(path!=='/api/contests/contest.yaml'||req.method!=='POST'||req.headers.get('content-type')!=='application/yaml'||await req.text()!==yaml.replace('id: finals','id: finals-copy'))
    return Response.json({message:'unexpected YAML request'},{status:400})
   const row={...common,id:imported,name:'决赛配置',external_id:'finals-copy',submission_enabled:false}
   contests.push(row)
   return Response.json(row,{status:201})
  }
 },{selected,edited,imported,yaml})
 await page.goto('/jury/contests')
 const catalogue=page.getByRole('combobox',{name:'当前比赛',exact:true})
 await expect(catalogue).toHaveValue(selected)
 await page.locator('section').filter({has:page.getByRole('heading',{name:'编辑比赛 B',exact:true})}).getByRole('button',{name:'编辑',exact:true}).click()
 await expect(page.getByText('导出赛事：编辑比赛 B',{exact:true})).toBeVisible()
 const downloadPending=page.waitForEvent('download')
 await page.getByRole('button',{name:'导出 YAML',exact:true}).click()
 const downloaded=await downloadPending
 expect(downloaded.suggestedFilename()).toBe('contest.yaml')
 const exported=await readFile(await downloaded.path(),'utf8')
 expect(exported).toBe(yaml)

 await page.getByLabel('赛事配置文件',{exact:true}).setInputFiles({name:'contest.yaml',mimeType:'application/yaml',buffer:Buffer.from(exported.replace('id: finals','id: finals-copy'))})
 await page.getByRole('button',{name:'导入 YAML',exact:true}).click()
 await expect(page.getByText('已导入赛事：决赛配置（finals-copy）。',{exact:true})).toBeVisible()
 await expect(catalogue.getByRole('option',{name:'决赛配置'})).toHaveAttribute('value',imported)
 await expect(catalogue).toHaveValue(selected)
})

test('browser YAML roundtrip preserves paused receipts on real PostgreSQL',async({page,request})=>{
 const base=process.env.DJ_WEB_REAL_API
 test.skip(!base,'requires the actual server and disposable PostgreSQL')
 const login=await request.post(base+'/api/identity/login',{data:{
  username:process.env.DJ_WEB_REAL_USER,password:process.env.DJ_WEB_REAL_PASSWORD,
 }})
 expect(login.ok()).toBeTruthy()
 const {access_token:token}=await login.json()
 const external='yaml-browser-'+Date.now()
 const created=await request.post(base+'/api/contests',{headers:{Authorization:'Bearer '+token},data:{
  name:'赛事配置实测',external_id:external,public:false,submission_enabled:false,
 }})
 expect(created.ok()).toBeTruthy()
 const contest=await created.json()
 await page.addInitScript(({token,id})=>{
  sessionStorage.setItem('domjudge.access',token)
  sessionStorage.setItem('domjudge.contest',id)
 },{token,id:contest.id})
 await page.goto('/jury/contests')
 const downloadPending=page.waitForEvent('download')
 await page.getByRole('button',{name:'导出 YAML',exact:true}).click()
 const yaml=await readFile(await (await downloadPending).path(),'utf8')
 expect(yaml).toContain('id: '+external)
 expect(yaml).toContain('submission_enabled: false')
 const newExternal=external+'-copy'
 await page.getByLabel('赛事配置文件',{exact:true}).setInputFiles({name:'contest.yaml',mimeType:'application/yaml',buffer:Buffer.from(yaml.replace('id: '+external,'id: '+newExternal))})
 const post=page.waitForResponse(r=>r.url().endsWith('/api/contests/contest.yaml')&&r.request().method()==='POST')
 await page.getByRole('button',{name:'导入 YAML',exact:true}).click()
 const response=await post
 expect(response.status()).toBe(201)
 const {id}=await response.json()
 await expect(page.getByText(`已导入赛事：赛事配置实测（${newExternal}）。`,{exact:true})).toBeVisible()
 const reloaded=await request.get(base+'/api/contests/'+id,{headers:{Authorization:'Bearer '+token}})
 expect(reloaded.ok()).toBeTruthy()
 expect(await reloaded.json()).toMatchObject({external_id:newExternal,lifecycle:'draft',submission_enabled:false})
 await expect(page.getByRole('combobox',{name:'当前比赛',exact:true})).toHaveValue(contest.id)
})
