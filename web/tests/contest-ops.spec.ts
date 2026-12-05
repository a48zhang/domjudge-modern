import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers exact contest dashboard and printing policy UI')

test('jury dashboard counts unclaimed questions and only shows permitted lifecycle actions',async({page})=>{
 const contest:components['schemas']['ContestDto']={
  id:'019441d4-0000-7000-8000-000000000001',name:'赛控测试赛',external_id:'ops-fixture',lifecycle:'active',
  start_time_enabled:false,start_time:'2026-12-04T12:00:00Z',freeze_time:null,end_time:'2026-12-04T16:00:00Z',
  unfreeze_time:null,removed_intervals:[],penalty_time:20,scoring_mode:'icpc',public:true,
 }
 await page.clock.setFixedTime(new Date('2026-12-04T13:00:00Z'))
 await page.addInitScript(initial=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  let contest=initial
  const base='/api/contests/'+contest.id
  const root={contest_id:contest.id,created_at:'2026-12-04T13:00:00Z',body:'Question',team_id:'test-team',published:false}
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/contests')return Response.json([contest])
   if(path==='/api/judging/hosts'||path==='/api/judging/errors'||path==='/api/judging/submissions')return Response.json([])
   if(path===base+'/clarifications')return Response.json([
    {...root,id:'unclaimed'},
    {...root,id:'assigned',claim_user_id:'judge'},
    {...root,id:'answered'},
    {...root,id:'answer',reply_to_id:'answered'},
    {...root,id:'announcement',team_id:null,published:true,body:'Announcement'},
   ])
   if(path===base+'/lifecycle'&&request.method==='POST'){
    if(request.headers.get('authorization')!=='Bearer test-jury')return new Response(null,{status:403})
    const body=await request.json()
    if(contest.lifecycle==='active'&&body.action==='start')contest={...contest,lifecycle:'started',start_time_enabled:true}
    else if(contest.lifecycle==='started'&&body.action==='freeze')contest={...contest,lifecycle:'frozen',freeze_time:'2026-12-04T13:00:00Z'}
    else return Response.json({message:'lifecycle conflict'},{status:409})
    return Response.json(contest)
   }
   return fetchOriginal(input,init)
  }
 },contest)
 await page.goto('/jury')
 const nav=page.getByRole('group',{name:'赛程快捷操作'})
 await expect(page.getByText('开赛待定',{exact:true}).first()).toBeVisible()
 await expect(page.getByRole('progressbar',{name:'赛程进度'})).toHaveCount(0)
 await expect(page.getByRole('link',{name:'未认领澄清'}).locator('..')).toHaveText('未认领澄清：1')
 await expect(nav.getByRole('button',{name:'停用赛事'})).toBeVisible()
 await expect(nav.getByRole('button',{name:'结束比赛'})).toHaveCount(0)
 await nav.getByRole('button',{name:'开始比赛'}).click()
 await expect(page.getByText('赛控测试赛 · started',{exact:true})).toBeVisible()
 await expect(page.getByRole('progressbar',{name:'赛程进度'}).first()).toBeVisible()
 await expect(nav.getByRole('button',{name:'停用赛事'})).toHaveCount(0)
 await nav.getByRole('button',{name:'封榜',exact:true}).click()
 await expect(page.getByText('赛控测试赛 · frozen',{exact:true})).toBeVisible()
 await expect(nav.getByRole('button',{name:'结束比赛'})).toBeVisible()
 await expect(nav.getByRole('button',{name:'封榜',exact:true})).toHaveCount(0)
})

test('team print form exposes server-enforced rate and pages, with no estimated remaining quota',async({page})=>{
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-team')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/capabilities')return Promise.resolve(Response.json({printing:true,cds:false}))
   if(/^\/api\/contests\/[^/]+\/print-jobs$/.test(path))return Promise.resolve(Response.json([]))
   return fetchOriginal(input,init)
  }
 })
 await page.goto('/team/print')
 const contents=page.getByRole('textbox',{name:'打印内容'})
 await expect(contents).toHaveAccessibleDescription('每队每 60 秒可提交一次，单次最多 20 页；每 60 行或遇到换页符分页。')
 await expect(page.getByRole('button',{name:'提交打印'})).toBeVisible()
})

test('jury clarifications keep questions and replies in three counted lanes',async({page})=>{
 const wrongRequests:string[]=[]
 page.on('request',request=>{if(new URL(request.url()).pathname.includes('/scoreboard/'))wrongRequests.push(request.url())})
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  const contest={id:'clarification-fixture',name:'澄清测试赛',external_id:'clarification-fixture',lifecycle:'started'}
  const base='/api/contests/'+contest.id
  const root={contest_id:contest.id,created_at:'2026-12-04T13:00:00Z',team_id:'test-team',published:false}
  let rows=[
   {...root,id:'unclaimed',body:'等待认领的问题',problem_id:'test-problem',unread:true},
   {...root,id:'claimed',body:'已经认领的问题',claim_user_id:'judge'},
   {...root,id:'answered',body:'已经回复的问题'},
   {...root,id:'reply',body:'裁判的原有回复',reply_to_id:'answered'},
   {...root,id:'announcement',body:'比赛公告正文',team_id:null,published:true},
  ]
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/contests')return Response.json([contest])
   if(path===base+'/problems')return Response.json([{id:'test-problem',label:'A'}])
   if(path===base+'/clarifications/unclaimed/claim'&&request.method==='POST'){
    rows=rows.map(row=>row.id==='unclaimed'?{...row,claim_user_id:'judge'}:row)
    return Response.json(rows[0])
   }
   if(path===base+'/clarifications')return Response.json(rows)
   return fetchOriginal(input,init)
  }
 })
 await page.goto('/jury/clarifications')
 const unclaimed=page.getByRole('region',{name:'未认领 1'})
 const claimed=page.getByRole('region',{name:'已认领 1'})
 const replied=page.getByRole('region',{name:'已回复 1'})
 await expect(unclaimed.getByText('等待认领的问题')).toBeVisible()
 await expect(claimed.getByText('已经认领的问题')).toBeVisible()
 await expect(page.getByLabel('澄清题目').getByRole('option',{name:'A'})).toHaveCount(1)
 expect(wrongRequests).toEqual([])
 await expect(replied.getByText('已经回复的问题')).toBeVisible()
 await expect(replied.getByText('裁判的原有回复')).toBeVisible()
 await expect(page.getByRole('region',{name:'公告与通知'}).getByText('比赛公告正文')).toBeVisible()
 await unclaimed.getByRole('button',{name:'回复',exact:true}).click()
 await expect(page.getByLabel('澄清题目')).toHaveValue('test-problem')
 await unclaimed.getByRole('button',{name:'认领',exact:true}).click()
 await expect(page.getByRole('region',{name:'未认领 0'})).toBeVisible()
 await expect(page.getByRole('region',{name:'已认领 2'}).getByText('等待认领的问题')).toBeVisible()
})


test('an unreleased catalog does not block a general Team question',async({page})=>{
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-team')
  const original=window.fetch.bind(window)
  const contest={id:'clarification-prestart',name:'赛前澄清',external_id:'clarification-prestart',lifecycle:'active',start_time_enabled:false,allow_submit:false}
  const base='/api/contests/'+contest.id
  let rows:{id:string;body:string;published:boolean}[]=[]
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/contests')return Response.json([contest])
   if(path===base+'/problems')return Response.json({error:'not_found'},{status:404})
   if(path===base+'/clarifications'){
    if(request.method==='POST'){
     const body=await request.json()
     if(body.problem_id)return Response.json({error:'bad_problem'},{status:400})
     const row={id:'new',body:body.body,published:false}
     rows=[...rows,row]
     return Response.json(row,{status:201})
    }
    return Response.json(rows)
   }
   return original(input,init)
  }
 })
 await page.goto('/team')
 const options=page.getByLabel('澄清题目')
 await expect(options.getByRole('option')).toHaveText(['常规'])
 await page.getByRole('textbox',{name:'提问'}).fill('比赛几点开始？')
 await page.getByRole('button',{name:'发送',exact:true}).click()
 await expect(page.getByText('比赛几点开始？',{exact:true})).toBeVisible()
 await expect(page.getByText('比赛题目暂不可用。',{exact:true})).toHaveCount(0)
})
