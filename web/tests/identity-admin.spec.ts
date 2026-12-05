import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers account settings, account edit and audit cursor')

test('admin saves account policy, edits a roster account and reads earlier audit entries',async({page})=>{
 const userId='019441d4-0000-7000-8000-000000000081'
 const olderId='019441d4-0000-7000-8000-000000000090'
 const user:components['schemas']['User']={id:userId,username:'fixture-team',roles:['team'],ip_allowlist:[],enabled:true}
 await page.addInitScript(({user:initialUser,olderId})=>{
  sessionStorage.setItem('domjudge.access','test-admin')
  const fetchOriginal=window.fetch.bind(window)
  let user=initialUser
  let settings={
   self_registration:false,self_password_change:true,
   ip_binding:true,ip_auto_bind:true,
  }
  const audit:components['schemas']['Audit'][]=Array.from({length:50},(_,index)=>({
   id:'019441d4-0000-7000-8000-'+String(index).padStart(12,'0'),
   created_at:'2026-12-03T10:00:00Z',action:'account.create',
   actor_id:null,target_id:user.id,payload:null,
  }))
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const url=new URL(request.url),path=url.pathname
   if(path==='/api/identity/me')return Response.json({user_id:'admin',roles:['admin']})
   if(path==='/api/identity/settings'){
    if(request.method==='PUT'){
     const next=await request.json()
     if(next.ip_binding!==true||next.ip_auto_bind!==true)return Response.json({message:'IP policy changed'},{status:400})
     settings=next
     audit.unshift({...audit[0],id:'settings',action:'identity.settings',payload:{self_registration:next.self_registration,self_password_change:next.self_password_change}})
    }
    return Response.json(settings)
   }
   if(path==='/api/identity/users')return Response.json([user])
   if(path==='/api/identity/users/'+user.id&&request.method==='PUT'){
    const body=await request.json()
    user={...user,...body}
    audit.unshift({...audit[0],id:'edited',action:'account.update',payload:{username:user.username}})
    return Response.json(user)
   }
   if(path==='/api/identity/audit'){
    const before=url.searchParams.get('before')
    const limit=Number(url.searchParams.get('limit'))
    if(!before)return Response.json(audit.slice(0,limit))
    if(before!==audit[limit-1]?.id)return Response.json({message:'Incorrect audit cursor'},{status:400})
    return Response.json([{...audit[0],id:olderId,action:'account.bootstrap'}])
   }
   return fetchOriginal(input,init)
  }
 },{user,olderId})
 await page.goto('/jury/users')
 await page.getByRole('checkbox',{name:'开放自助注册'}).check()
 await page.getByRole('checkbox',{name:'允许自助修改密码'}).uncheck()
 await page.getByRole('button',{name:'保存账号设置'}).click()
 await expect(page.getByText('账号设置已保存。',{exact:true})).toBeVisible()
 await page.getByRole('button',{name:'编辑 fixture-team'}).click()
 await page.getByRole('textbox',{name:'账号用户名'}).fill('renamed-team')
 await page.getByRole('checkbox',{name:'jury',exact:true}).check()
 await page.getByRole('textbox',{name:'IP 白名单'}).fill('192.0.2.0/24')
 await page.getByRole('button',{name:'保存账号资料'}).click()
 const edited=page.getByRole('row').filter({has:page.getByRole('cell',{name:'renamed-team',exact:true})})
 await expect(edited).toContainText('team、jury')
 await expect(edited).toContainText('192.0.2.0/24')
 const audit=page.getByRole('table',{name:'审计日志',exact:true})
 const update=audit.getByRole('row').filter({hasText:'account.update'})
 await update.getByText('查看详情').click()
 await expect(update).toContainText('"username": "renamed-team"')
 await expect(audit.getByRole('row').filter({hasText:'identity.settings'})).toBeVisible()
 await page.getByRole('button',{name:'加载更早的记录'}).click()
 await expect(audit.getByRole('row').filter({hasText:'account.bootstrap'})).toBeVisible()
 await expect(page.getByRole('button',{name:'加载更早的记录'})).toHaveCount(0)
})
