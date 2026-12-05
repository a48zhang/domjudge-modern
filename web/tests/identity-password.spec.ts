import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers password flows and server policy')

test('admin resets an account password and a signed-in team changes its own password',async({page})=>{
 const user='019441d4-0000-7000-8000-000000000081'
 await page.addInitScript(target=>{
  const mode=new URL(location.href).searchParams.get('fixture')
  sessionStorage.setItem('domjudge.access',mode==='admin'?'test-admin':'test-team')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   const forbidden=()=>Response.json({message:'wrong password request'},{status:403})
   if(path==='/api/identity/me'&&mode==='admin')return Response.json({user_id:'administrator',roles:['admin']})
   if(path==='/api/identity/settings')return Response.json({self_registration:false,self_password_change:mode!=='disabled',ip_binding:false,ip_auto_bind:false})
   if(path==='/api/identity/users')return Response.json([{id:target,username:'fixture-team',roles:['team'],enabled:true,ip_allowlist:[]}])
   if(path==='/api/identity/audit')return Response.json([])
   if(path==='/api/identity/users/'+target+'/password'&&request.method==='PUT'){
    const body=await request.json()
    if(request.headers.get('authorization')!=='Bearer test-admin'||Object.keys(body).length!==1||body.new_password!=='temporary-fixture-password')return forbidden()
    return new Response(null,{status:204})
   }
   if(path==='/api/identity/password'&&request.method==='PUT'){
    const body=await request.json()
    if(request.headers.get('authorization')!=='Bearer test-team'||Object.keys(body).length!==2||body.new_password!=='team-fixture-new-password')return forbidden()
    if(body.current_password!=='team-fixture-current-password')return Response.json({message:'unauthorized'},{status:401})
    if(mode==='disabled-after-load')return Response.json({error:'self_password_change_disabled'},{status:403})
    return new Response(null,{status:204})
   }
   return fetchOriginal(input,init)
  }
 },user)
 await page.goto('/jury/users?fixture=admin')
 await page.getByRole('button',{name:'重置密码 fixture-team',exact:true}).click()
 const newPassword=page.getByLabel('新密码',{exact:true})
 await newPassword.fill('temporary-fixture-password')
 await page.getByRole('button',{name:'保存新密码',exact:true}).click()
 await expect(page.getByText('密码已重置。',{exact:true})).toBeVisible()
 await expect(newPassword).toHaveValue('')
 await page.goto('/team')
 await page.getByRole('link',{name:'修改密码',exact:true}).click()
 const currentPassword=page.getByLabel('当前密码',{exact:true})
 await currentPassword.fill('wrong-fixture-password')
 await newPassword.fill('team-fixture-new-password')
 await page.getByRole('button',{name:'修改密码',exact:true}).click()
 await expect(page.getByRole('alert')).toContainText('当前密码不正确')
 await expect(currentPassword).toHaveValue('')
 await expect(newPassword).toHaveValue('')
 await currentPassword.fill('team-fixture-current-password')
 await newPassword.fill('team-fixture-new-password')
 await page.getByRole('button',{name:'修改密码',exact:true}).click()
 await expect(page.getByText('密码已修改。',{exact:true})).toBeVisible()
 await expect(currentPassword).toHaveValue('')
 await expect(newPassword).toHaveValue('')
 await page.goto('/account/password?fixture=disabled-after-load')
 await currentPassword.fill('team-fixture-current-password')
 await newPassword.fill('team-fixture-new-password')
 await page.getByRole('button',{name:'修改密码',exact:true}).click()
 await expect(page.getByRole('alert')).toContainText('当前未开放自助修改密码。')
 await page.goto('/account/password?fixture=disabled')
 await expect(page.getByText('当前未开放自助修改密码。',{exact:true})).toBeVisible()
 await expect(page.getByRole('link',{name:'修改密码',exact:true})).toHaveCount(0)
 await expect(currentPassword).toHaveCount(0)
})
