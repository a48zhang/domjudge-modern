import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture verifies public contest and material scope')

test('public problems use the selected open public contest even for a signed-in juror',async({page})=>{
 const first='019441d4-0000-7000-8000-000000000031'
 const next='019441d4-0000-7000-8000-000000000032'
 const secret='019441d4-0000-7000-8000-000000000033'
 const assigned='019441d4-0000-7000-8000-00000000003a'
 await page.addInitScript(({first,next,secret,assigned})=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  sessionStorage.setItem('domjudge.contest',secret)
  const original=window.fetch.bind(window)
  const opened={id:first,name:'已开赛',public:true,lifecycle:'started'}
  const scheduled={id:next,name:'未开赛',public:true,lifecycle:'active'}
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const url=new URL(request.url),path=url.pathname,publicOnly=url.searchParams.get('public_only')==='true'
   const reply=(body:unknown,status=200)=>Promise.resolve(Response.json(body,{status}))
   if(path==='/api/identity/me')return reply({user_id:'jury',roles:['jury']})
   if(path==='/api/contests')return reply(publicOnly?[opened,scheduled]:[opened,scheduled,{id:secret,name:'仅裁判可见',public:false,lifecycle:'started'}])
   if(path==='/api/problems')return reply([{id:'library',name:'与本场无关的公开题'}])
   if(path===`/api/contests/${first}/problems`&&publicOnly)return reply([{id:assigned,label:'A',name:'已分配的题目'}])
   if(path===`/api/contests/${next}/problems`&&publicOnly)return reply({message:'not found'},404)
   const base=`/api/problems/${assigned}`
   if(path===`${base}/materials`&&publicOnly&&url.searchParams.get('contest_id')===first){
    const input={path:'data/sample/a.in',key:'input',sha256:'input',size:1}
    const answer={path:'data/sample/a.ans',key:'answer',sha256:'answer',size:1}
    return reply({limits:{time_limit:1,memory:128},statements:[],attachments:[],samples:[{id:'a',input,answer}]})
   }
   if(path===`${base}/samples.zip`&&publicOnly&&url.searchParams.get('contest_id')===first){
    return Promise.resolve(new Response('public scope sample'))
   }
   return original(input,init)
  }
 },{first,next,secret,assigned})

 await page.goto('/public/problems')
 const contest=page.getByRole('combobox',{name:'当前比赛'})
 await expect(contest).toHaveValue(first)
 await expect(contest.locator('option')).toHaveCount(2)
 await expect(page.getByText('与本场无关的公开题')).toHaveCount(0)
 await page.getByRole('button',{name:'已分配的题目'}).click()
 await expect(page.getByText(/内存限制 128 MiB/)).toBeVisible()
 const download=page.waitForEvent('download')
 await page.getByRole('button',{name:'下载样例包'}).click()
 expect((await download).suggestedFilename()).toBe('samples.zip')
 await contest.selectOption(next)
 await expect(page.getByText('暂无题目')).toBeVisible()
 await expect(page.getByText('已分配的题目')).toHaveCount(0)
 await expect(page.getByRole('button',{name:'下载样例包'})).toHaveCount(0)
})
