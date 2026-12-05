import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture verifies two competition-scoped problem lists')

test('team sees the selected contest problems and opens materials in the same contest',async({page})=>{
 const first='019441d4-0000-7000-8000-000000000001'
 const second='019441d4-0000-7000-8000-000000000002'
 const a='019441d4-0000-7000-8000-00000000001a'
 const b='019441d4-0000-7000-8000-00000000001b'
 await page.addInitScript(({first,second,a,b})=>{
  const original=window.fetch.bind(window)
  function problem(id:string,label:string,name:string){return{id,label,name}}
  const contests=[{id:first,name:'甲赛',lifecycle:'started'},{id:second,name:'乙赛',lifecycle:'started'}]
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const url=new URL(request.url),path=url.pathname
   const reply=(body:unknown,status=200)=>Promise.resolve(Response.json(body,{status}))
   const signedIn=request.headers.get('Authorization')==='Bearer test-team'
   if(path==='/api/identity/login')return reply({access_token:'test-team'})
   if(path==='/api/identity/me')return reply(signedIn?{user_id:'team',roles:['team']}:{user_id:null,roles:['public']})
   if(path==='/api/contests'){
    if(!signedIn)document.body.dataset.anonymousCatalog='loaded'
    return reply(signedIn?contests:[])
   }
   if(path==='/api/problems')return reply([problem('library','L','全局题库题目')])
   if(path===`/api/contests/${first}/problems`)return reply([problem(a,'A','甲赛专属题目')])
   if(path===`/api/contests/${second}/problems`)return reply([problem(b,'B','乙赛专属题目')])
   for(const [id,contest,memory] of [[a,first,64],[b,second,256]] as const){
    if(path===`/api/problems/${id}/materials`){
     if(url.searchParams.get('contest_id')!==contest)return reply({message:'Wrong contest scope'},404)
     return reply({limits:{time_limit:1,memory},statements:[],attachments:[],samples:[]})
    }
   }
   return original(input,init)
  }
 },{first,second,a,b})
 await page.goto('/login')
 await expect(page.locator('body')).toHaveAttribute('data-anonymous-catalog','loaded')
 await page.getByRole('textbox',{name:'用户名'}).fill('test-team')
 await page.getByLabel('密码').fill('fixture-password')
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await page.getByRole('navigation',{name:'队伍导航'}).getByRole('link',{name:'题目',exact:true}).click()
 const table=page.getByRole('table',{name:'比赛题目'})
 const firstProblem=table.getByRole('button',{name:'甲赛专属题目'})
 await expect(firstProblem).toBeVisible()
 await expect(table.getByText('全局题库题目')).toHaveCount(0)
 await firstProblem.click()
 await expect(page.getByText(/内存限制 64 MiB/)).toBeVisible()
 await page.getByRole('combobox',{name:'当前比赛'}).selectOption(second)
 await expect(firstProblem).toHaveCount(0)
 await expect(page.getByText(/内存限制 64 MiB/)).toHaveCount(0)
 const secondProblem=table.getByRole('button',{name:'乙赛专属题目'})
 await expect(secondProblem).toBeVisible()
 await secondProblem.click()
 await expect(page.getByText(/内存限制 256 MiB/)).toBeVisible()
})
