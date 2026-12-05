import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers IP setting controls and team sign-in')

test('admin enables first-bind and the team explicitly signs in by IP',async({page})=>{
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-admin')
  const fetchOriginal=window.fetch.bind(window)
  let settings={self_registration:false,self_password_change:true,ip_binding:false,ip_auto_bind:false}
  let attempts=0
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname,auth=request.headers.get('authorization')
   if(path==='/api/identity/settings'){
    if(request.method==='PUT'){
     if(auth!=='Bearer test-admin')return Response.json({}, {status:403})
     const body=await request.json()
     if(body.self_registration!==false||body.self_password_change!==true)return Response.json({}, {status:400})
     settings=body
    }
    return Response.json(settings)
   }
   if(path==='/api/identity/users')return Response.json([])
   if(path==='/api/identity/audit')return Response.json([])
   if(path==='/api/identity/me'&&auth==='Bearer test-admin')return Response.json({user_id:'admin',roles:['admin']})
   if(path==='/api/identity/ip-login'&&request.method==='POST'){
    if(!settings.ip_binding||!settings.ip_auto_bind||attempts++===0)return Response.json({message:'unauthorized'},{status:401})
    return Response.json({access_token:'test-team',token_type:'Bearer',expires_in:28800})
   }
   return fetchOriginal(input,init)
  }
 })
 await page.goto('/jury/users')
 const enabled=page.getByRole('checkbox',{name:'启用 IP 登录'})
 const bind=page.getByRole('checkbox',{name:'首次密码登录时自动绑定 IP'})
 await expect(bind).toBeDisabled()
 await enabled.check()
 await bind.check()
 await page.getByRole('button',{name:'保存账号设置'}).click()
 await expect(page.getByText('账号设置已保存。',{exact:true})).toBeVisible()
 await page.getByRole('button',{name:'退出',exact:true}).click()
 await page.getByRole('link',{name:'登录',exact:true}).click()
 const ipLogin=page.getByRole('button',{name:'队伍 IP 登录',exact:true})
 await ipLogin.click()
 await expect(page.getByRole('alert')).toContainText('当前网络未匹配可登录的队伍账号')
 await ipLogin.click()
 await expect(page).toHaveURL(/\/team$/)
})
