import {expect,test} from '@playwright/test'
import {execFile} from 'node:child_process'
import {mkdtemp,readFile,rm,writeFile} from 'node:fs/promises'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {promisify} from 'node:util'

const cli=process.env.DJ_NATIVE_SUBMIT_PY
test.skip(!process.env.DJ_WEB_REAL_API||!process.env.DJ_WEB_REAL_STORAGE||!cli,
 'requires the actual server, disposable object storage, and the official DOMjudge submit client')

test('scheduled Team and native receipts open on time and late receipts do not count',async({page,request})=>{
 test.setTimeout(45_000)
 const base=process.env.DJ_WEB_REAL_API!
 const auth=async(username:string,password:string)=>{
  const response=await request.post(base+'/api/identity/login',{data:{username,password}})
  expect(response.ok()).toBeTruthy()
  return (await response.json()).access_token as string
 }
 const admin=await auth(process.env.DJ_WEB_REAL_USER!,process.env.DJ_WEB_REAL_PASSWORD!)
 const mutate=async(path:string,method:string,data:unknown,mime='application/json')=>{
  const r=await request.fetch(base+path,{method,data,headers:{Authorization:'Bearer '+admin,'Content-Type':mime}})
  expect(r.ok(),`${method} ${path} ${r.status()}: ${await r.text()}`).toBeTruthy()
  return r.json()
 }
 const nonce=Date.now()
 const username='scheduled-'+nonce,password='schedule-fixture-password'
 const [{user}]=await mutate('/api/identity/users/batch','POST',{accounts:[{username,password,roles:['team']}]})
 const teamToken=await auth(username,password)
 const cfg={external_id:username,name:'Scheduled start '+nonce,public:false}
 const contest=await mutate('/api/contests','POST',{...cfg,start_time_enabled:false,start_time:new Date(nonce-60_000).toISOString()})
 const scope='/api/contests/'+contest.id
 const problem=await mutate('/api/problems','POST',{external_id:'sum-'+nonce,name:'Sum',visibility:'private'})
 const problemUrl='/api/problems/'+problem.id
 const fixture=(name:string)=>readFile(new URL('./fixtures/'+name,import.meta.url))
 const version=await mutate(problemUrl+'/versions','POST',await fixture('sum.zip'),'application/zip')
 await mutate(problemUrl+'/active-version','PUT',{version_id:version.id})
 await mutate(scope+'/problems','PUT',{problem_id:problem.id,short_name:'A'})
 await mutate(scope+'/teams','PUT',{external_id:username,name:'Scheduled Team',user_id:user.id})
 const compiler=await mutate('/api/problems/executables?name='+username+'&type=compile','POST',await fixture('compiler.zip'),'application/zip')
 const language=await mutate('/api/problems/languages','POST',{name:'C++ '+nonce,extensions:['cpp'],entry_point_required:false,allow_submit:true,time_factor:1,compile_exec_hash:compiler.sha256})
 await mutate(scope+'/lifecycle','POST',{action:'activate'})

 const headers={Authorization:'Bearer '+teamToken}
 const source='int main(){return 0;}'
 const upload=await request.post(base+'/api/judging/source',{data:Buffer.from(source),headers:{...headers,'Content-Type':'application/octet-stream'}})
 expect(upload.ok()).toBeTruthy()
 const {sha256}=await upload.json()
 const submitViaJson=()=>request.post(base+'/api/judging/submissions',{headers,data:{
  contest_id:contest.id,problem_id:problem.id,language_id:language.id,files:[{name:'time.cpp',sha256}],
 }})
 const lifecycle=async()=> (await (await request.get(base+scope,{headers})).json()).lifecycle
 expect((await submitViaJson()).status()).toBe(403)
 await page.goto('/login')
 await page.getByRole('textbox',{name:'用户名'}).fill(username)
 await page.getByLabel('密码').fill(password)
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await expect(page).toHaveURL(/\/team$/)
 await page.getByRole('combobox',{name:'当前比赛'}).selectOption(contest.id)
 const problems=page.getByRole('combobox',{name:'提交题目',exact:true})
 await expect(problems).toBeDisabled()

 const start=Date.now()+5_500,end=start+14_000
 await mutate(scope,'PUT',{...cfg,start_time_enabled:true,start_time:new Date(start).toISOString(),end_time:new Date(end).toISOString()})
 expect(await lifecycle()).toBe('active')
 expect((await submitViaJson()).status()).toBe(403)
 await expect(problems).toBeEnabled({timeout:10_000})
 await problems.selectOption({label:'A · Sum'})
 await page.locator('input[type=file]').setInputFiles({name:'web.cpp',mimeType:'text/x-c++src',buffer:Buffer.from(source)})
 await page.getByRole('combobox',{name:'语言',exact:true}).selectOption({label:'C++ '+nonce})
 await page.getByRole('button',{name:'提交',exact:true}).click()
 await expect(page.getByText('提交已受理。')).toBeVisible()
 expect(await lifecycle()).toBe('active')

 const board=async()=>{
  const r=await request.get(base+'/api/ccs/contests/'+cfg.external_id+'/scoreboard',{headers:{Authorization:'Bearer '+admin}})
  expect(r.ok()).toBeTruthy()
  return (await r.json()).rows
 }
 const cliDir=await mkdtemp(join(tmpdir(),'domjudge-scheduled-'))
 try {
  const netrc=join(cliDir,'netrc')
  await writeFile(netrc,`machine ${new URL(base).hostname} login ${username} password ${password}\n`,{mode:0o600})
  const native=async(file:string)=>{
   await writeFile(join(cliDir,file),source)
   return promisify(execFile)(process.env.DJ_NATIVE_SUBMIT_PYTHON??'python3',[cli!,'-u',base,'-c',cfg.external_id,'-p','A','-l','cpp','-q','-y',file],{
    cwd:cliDir,env:{...process.env,NETRC:netrc},timeout:8_000,
   })
  }
  expect((await native('cli.cpp')).stdout).toMatch(/Submission received: id = s[\da-f-]+/)

  const beforeLate=await board()
  expect(beforeLate[0].problems[0].num_pending).toBe(2)
  await expect.poll(()=>Date.now(),{timeout:17_000}).toBeGreaterThanOrEqual(end)
  expect(await lifecycle()).toBe('active')
  await expect(problems).toBeEnabled()
  await page.locator('input[type=file]').setInputFiles({name:'web-late.cpp',mimeType:'text/x-c++src',buffer:Buffer.from(source)})
  const posted=page.waitForResponse(r=>r.url().endsWith('/api/judging/submissions')&&r.request().method()==='POST')
  await page.getByRole('button',{name:'提交',exact:true}).click()
  const webReceipt=await posted
  expect(webReceipt.status()).toBe(201)
  const {id:webId}=await webReceipt.json()

  const ended=await mutate(scope+'/lifecycle','POST',{action:'end'})
  expect(ended.lifecycle).toBe('ended')
  expect(Date.parse(ended.started_at)).toBe(start)
  expect(Date.parse(ended.end_time)).toBe(end)
  const nativeResult=await native('cli-late.cpp')
  const match=nativeResult.stdout.match(/Submission received: id = (s[\da-f-]+)/)
  expect(match).not.toBeNull()
  const nativeId=match![1].slice(1)
  expect(await board()).toEqual(beforeLate)

  const submissions=page.getByRole('table',{name:'队伍提交列表'})
  await expect(submissions.locator('[title="'+webId+'"]').locator('xpath=../..').getByText('迟交',{exact:true})).toBeVisible()
  await expect(submissions.locator('[title="'+nativeId+'"]').locator('xpath=../..').getByText('迟交',{exact:true})).toBeVisible()
  const legacyPath=base+'/api/contests/'+cfg.external_id+'/submissions'
  const legacyHeaders={Authorization:'Basic '+Buffer.from(username+':'+password).toString('base64')}
  const ordinary=await request.get(legacyPath,{headers:legacyHeaders})
  expect(ordinary.ok()).toBeTruthy()
  const ids=(await ordinary.json()).map((row:{id:string})=>row.id)
  expect(ids).toHaveLength(2)
  expect(ids).not.toContain(nativeId)
  const byId=await request.get(legacyPath+'/'+nativeId,{headers:legacyHeaders})
  expect(byId.ok(),'own late submission HTTP '+byId.status()).toBeTruthy()
  expect((await byId.json()).id).toBe(nativeId)

  await mutate(scope,'PUT',{...cfg,start_time_enabled:true,start_time:new Date(start).toISOString(),
   end_time:new Date(end).toISOString(),submission_enabled:false})
  expect((await submitViaJson()).status()).toBe(403)
  const paused=await request.post(legacyPath,{headers:legacyHeaders,multipart:{
   problem:'A',language:'cpp','code[]':{name:'paused.cpp',mimeType:'text/x-c++src',buffer:Buffer.from(source)},
  }})
  expect(paused.status()).toBe(400)
  expect(await paused.json()).toEqual({code:400,message:'Submissions for contest (temporarily) disabled'})
  await expect(native('paused.cpp')).rejects.toThrow()
  await expect(problems).toBeDisabled()
 } finally {await rm(cliDir,{recursive:true,force:true})}
})
