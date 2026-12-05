import {expect,test} from '@playwright/test'
import {verifyLiveDiagnostics} from './live-run-fixture'

test.skip(!process.env.DJ_WEB_REAL_API,'requires a disposable server with a bootstrapped admin')

test('live public standings and admin contest readiness use the real server',async({page,request})=>{
 const base=process.env.DJ_WEB_REAL_API!
 const username=process.env.DJ_WEB_REAL_USER!
 const password=process.env.DJ_WEB_REAL_PASSWORD!
 const auth=await request.post(base+'/api/identity/login',{data:{username,password}})
 expect(auth.ok()).toBeTruthy()
 const {access_token}=await auth.json()
 const nonce=Date.now()
 const contest=await request.post(base+'/api/contests',{headers:{Authorization:'Bearer '+access_token},data:{external_id:'contest-'+nonce,name:'Browser contest '+nonce,public:true,start_time_enabled:true,start_time:new Date(nonce-60_000).toISOString(),end_time:new Date(nonce+3_600_000).toISOString()}})
 expect(contest.ok()).toBeTruthy()
 const {id}=await contest.json()
 const category=await request.put(base+`/api/contests/${id}/categories`,{headers:{Authorization:'Bearer '+access_token},data:{external_id:'open',name:'公开分组'}})
 expect(category.ok()).toBeTruthy()
 const published=await request.post(base+`/api/contests/${id}/lifecycle`,{headers:{Authorization:'Bearer '+access_token},data:{action:'activate'}})
 expect(published.ok()).toBeTruthy()
 await page.goto('/public/scoreboard')
 await page.getByRole('combobox',{name:'当前比赛'}).selectOption(id)
 const scoreboard=page.getByRole('table',{name:'比赛榜单'})
 await expect(scoreboard).toBeVisible()
 await expect(page.getByRole('combobox',{name:'分组',exact:true})).toContainText('公开分组')
 await expect(page.getByRole('status').filter({hasText:'实时事件已连接'})).toBeVisible()
 const team=await request.put(base+`/api/contests/${id}/teams`,{headers:{Authorization:'Bearer '+access_token},data:{external_id:'live-team',name:'由实时事件更新的队伍'}})
 expect(team.ok()).toBeTruthy()
 await expect(scoreboard).toContainText('由实时事件更新的队伍')
 await page.goto('/login')
 await page.getByRole('textbox',{name:'用户名'}).fill(username)
 await page.getByLabel('密码').fill(password)
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await expect(page).toHaveURL(/\/jury$/)
 await page.getByRole('link',{name:'管理',exact:true}).click()
 await page.getByRole('main').getByRole('link',{name:'题目',exact:true}).click()
 const external='browser-problem-'+nonce
 await page.getByRole('textbox',{name:'题目外部 ID'}).fill(external)
 await page.getByRole('button',{name:'创建题目'}).click()
 await expect(page.getByRole('row').filter({hasText:external})).toBeVisible()
 await page.getByRole('link',{name:'管理',exact:true}).click()
 await page.getByRole('link',{name:'配置自检',exact:true}).click()
 await expect(page.getByRole('row').filter({hasText:'contest_problems'})).toContainText('未通过')
 await expect(page.getByText('有未通过项')).toBeVisible()
})

test('contestant uploads a source and views it via the real server',async({page,request})=>{
 test.skip(process.env.DJ_WEB_REAL_STORAGE!=='1','requires disposable S3-compatible storage')
 const base=process.env.DJ_WEB_REAL_API!
 const nonce=Date.now()
 const user='participant-'+nonce
 const password='browser-local-test-password'
 const auth=await request.post(base+'/api/identity/login',{data:{username:process.env.DJ_WEB_REAL_USER,password:process.env.DJ_WEB_REAL_PASSWORD}})
 expect(auth.ok()).toBeTruthy()
 const {access_token}=await auth.json()
 const mutate=async(path:string,method:string,data:unknown,mime='application/json')=>{
  const res=await request.fetch(base+path,{method,data,headers:{Authorization:'Bearer '+access_token,'Content-Type':mime}})
  expect(res.ok(),`${method} ${path} ${res.status()}: ${await res.text()}`).toBeTruthy()
  return res.status()===204?undefined:await res.json()
 }
 const [{user:contestant}]=await mutate('/api/identity/users/batch','POST',{accounts:[{username:user,password,roles:['team']}]})
 const contest=await mutate('/api/contests','POST',{external_id:'contest-team-'+nonce,name:'Browser team contest '+nonce,public:true,start_time_enabled:true,start_time:new Date(Date.now()-60_000).toISOString(),end_time:new Date(Date.now()+3_600_000).toISOString()})
 const id=contest.id
 const problem=await mutate('/api/problems','POST',{external_id:'sum-'+nonce,name:'Sum',visibility:'private'})
 const {readFileSync}=await import('node:fs')
 const version=await mutate('/api/problems/'+problem.id+'/versions','POST',readFileSync(new URL('./fixtures/sum.zip',import.meta.url)),'application/zip')
 await mutate('/api/problems/'+problem.id+'/active-version','PUT',{version_id:version.id})
 await mutate('/api/contests/'+id+'/problems','PUT',{problem_id:problem.id,short_name:'A'})
 await mutate('/api/contests/'+id+'/teams','PUT',{external_id:'team-'+nonce,name:'Playwright live team',user_id:contestant.id})
 const compiler=await mutate('/api/problems/executables?name=compiler-'+nonce+'&type=compile','POST',readFileSync(new URL('./fixtures/compiler.zip',import.meta.url)),'application/zip')
 await mutate('/api/problems/languages','POST',{name:'C++ '+nonce,extensions:['cpp'],entry_point_required:false,allow_submit:true,time_factor:1,compile_exec_hash:compiler.sha256})
 await mutate('/api/contests/'+id+'/lifecycle','POST',{action:'activate'})
 await mutate('/api/contests/'+id+'/lifecycle','POST',{action:'start'})
 await page.goto('/login')
 await page.getByRole('textbox',{name:'用户名'}).fill(user)
 await page.getByLabel('密码').fill(password)
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await expect(page).toHaveURL(/\/team$/)
 await page.getByRole('combobox',{name:'当前比赛'}).selectOption(id)
 await expect(page.getByRole('table',{name:'本队榜单'})).toContainText('Playwright live team')
 await page.getByRole('combobox',{name:'提交题目',exact:true}).selectOption({label:'A · Sum'})
 const source='int main(){return 0;}'
 await page.locator('input[type=file]').setInputFiles({name:'sum.cpp',mimeType:'text/x-c++src',buffer:Buffer.from(source)})
 await page.getByRole('combobox',{name:'语言',exact:true}).selectOption({label:'C++ '+nonce})
 await page.getByRole('button',{name:'提交',exact:true}).click()
 await expect(page.getByText('提交已受理。')).toBeVisible()
 await page.locator('a[href^="/team/submissions/"]').click()
 await page.getByRole('button',{name:'sum.cpp'}).click()
 await expect(page.getByLabel('源码',{exact:true})).toHaveText(source)
 const nativeUrl=new URL(page.url()).pathname.replace('/team/submissions/','/team/submission/')
 await page.goto(nativeUrl)
 await page.getByRole('button',{name:'sum.cpp'}).click()
 await expect(page.getByLabel('源码',{exact:true})).toHaveText(source)
 const submissionId=nativeUrl.split('/').at(-1)!
 await verifyLiveDiagnostics(page,{submissionId,contestId:id,username:user,password})
 await verifyPagination(page,submissionId)
})

async function verifyPagination(page:import('@playwright/test').Page,submissionId:string){
 const db=process.env.DJ_WEB_PAGINATION_DB
 if(!db)return
 const parsed=new URL(db)
 if(parsed.hostname!=='127.0.0.1'||!parsed.protocol.startsWith('postgres'))throw Error('DJ_WEB_PAGINATION_DB must be a disposable loopback PostgreSQL URL')
 const {execFileSync}=await import('node:child_process')
 execFileSync('psql',[db,'-X','-q','-v','ON_ERROR_STOP=1','-v','fixture_id='+submissionId],{input:`
 INSERT INTO submissions(id, contest_id, scope_type, problem_id, problem_version_id,
  team_id, user_id, language_id, entry_point, files_manifest, valid, created_at)
 SELECT gen_random_uuid(), s.contest_id, s.scope_type, s.problem_id, s.problem_version_id,
  s.team_id, s.user_id, s.language_id, s.entry_point, s.files_manifest, n%2=0,
  s.created_at - n*INTERVAL '1 second'
 FROM submissions s CROSS JOIN generate_series(1,257) n WHERE s.id=:'fixture_id'::uuid;
 `})
 await page.goto('/login')
 await page.getByRole('textbox',{name:'用户名'}).fill(process.env.DJ_WEB_REAL_USER!)
 await page.getByLabel('密码').fill(process.env.DJ_WEB_REAL_PASSWORD!)
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await page.getByRole('link',{name:'提交',exact:true}).click()
 const table=page.getByRole('table',{name:'裁判提交列表'})
 const viewport=table.locator('..')
 await expect(page.getByText('已加载 50 条提交',{exact:true})).toBeVisible()
 for(const loaded of [100,150,200,250,258]){
  await viewport.evaluate(node=>node.scrollTo(0,node.scrollHeight))
  await expect(page.getByText(`已加载 ${loaded} 条提交${loaded===258?'，已到末尾':''}`,{exact:true})).toBeVisible()
 }
 await page.getByRole('combobox',{name:'有效状态',exact:true}).selectOption('false')
 await expect(page.getByText('已加载 50 条提交',{exact:true})).toBeVisible()
 const firstRow=page.getByRole('table',{name:'裁判提交列表'}).locator('tbody tr').filter({hasText:'已忽略'}).first()
 await expect(firstRow).toBeVisible()
}
