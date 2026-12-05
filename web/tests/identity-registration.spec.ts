import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers registration capabilities and route mounting')

test('registration follows capabilities without a second permission request',async({page})=>{
 await page.addInitScript(()=>{
  const enabled=new URL(location.href).searchParams.get('fixture')==='open'
  const fetchOriginal=window.fetch.bind(window)
  for(const name of ['capabilities','settings','registration'])sessionStorage.setItem('registration.fixture.'+name,'0')
  const count=(name:string)=>{
   const key='registration.fixture.'+name
   sessionStorage.setItem(key,String(Number(sessionStorage.getItem(key))+1))
  }
  const team={id:'019441d4-0000-7000-8000-000000000081',username:'registration-team',roles:['team'],enabled:true,ip_allowlist:[]}
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/capabilities'){
    count('capabilities')
    return Response.json({printing:false,cds:false,registration:enabled})
   }
   if(path==='/api/identity/settings'){
    count('settings')
    // The form, navigation and CTA must take their registration state from capabilities.
    return Response.json({self_registration:!enabled,self_password_change:true,ip_binding:false,ip_auto_bind:false})
   }
   if(path==='/api/identity/me'){
    const signedIn=request.headers.get('authorization')==='Bearer test-registration-team'
    return Response.json({user_id:signedIn?team.id:null,roles:signedIn?team.roles:['public']})
   }
   if(path==='/api/identity/register'&&request.method==='POST'){
    count('registration')
    const body=await request.json()
    if(!enabled||body.username!==team.username||body.password!=='fixture-password')return Response.json({}, {status:400})
    return Response.json(team,{status:201})
   }
   if(path==='/api/identity/login'&&request.method==='POST'){
    return Response.json({access_token:'test-registration-team',token_type:'Bearer',expires_in:28800})
   }
   return fetchOriginal(input,init)
  }
 })
 const calls=(name:string)=>page.evaluate(key=>Number(sessionStorage.getItem('registration.fixture.'+key)),name)
 await page.goto('/register?fixture=closed')
 await expect(page.getByText('当前未开放自助注册。',{exact:true})).toBeVisible()
 await expect(page.getByRole('textbox',{name:'用户名',exact:true})).toHaveCount(0)
 await expect(page.getByRole('link',{name:'注册',exact:true})).toHaveCount(0)
 expect(await calls('capabilities')).toBe(1)
 expect(await calls('settings')).toBe(0)
 await page.getByRole('link',{name:'登录',exact:true}).click()
 await expect(page.getByRole('textbox',{name:'用户名',exact:true})).toBeVisible()
 await expect.poll(()=>calls('settings')).toBe(1)
 await expect(page.getByRole('link',{name:'注册账号',exact:true})).toHaveCount(0)
 expect(await calls('capabilities')).toBe(1)

 await page.goto('/login?fixture=open')
 await expect.poll(()=>calls('settings')).toBe(1)
 await expect(page.getByRole('link',{name:'注册',exact:true})).toBeVisible()
 await page.getByRole('link',{name:'注册账号',exact:true}).click()
 await expect(page.getByRole('button',{name:'注册并登录',exact:true})).toBeVisible()
 expect(await calls('capabilities')).toBe(1)
 expect(await calls('settings')).toBe(1)
 await page.getByRole('textbox',{name:'用户名',exact:true}).fill('registration-team')
 await page.getByLabel('密码',{exact:true}).fill('fixture-password')
 await page.getByRole('button',{name:'注册并登录',exact:true}).click()
 await expect(page).toHaveURL(/\/team$/)
 expect(await calls('registration')).toBe(1)
})
