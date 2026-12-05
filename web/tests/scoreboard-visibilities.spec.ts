import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture supplies scoreboard categories')

test('jury filters hidden and unofficial teams independently',async({page})=>{
 const rows=[
  {team_id:'main',name:'正式队',hidden:false,unofficial:false,rank:1},
  {team_id:'hidden',name:'隐藏正式队',hidden:true,unofficial:false,rank:2},
  {team_id:'showcase',name:'展示队',hidden:false,unofficial:true,rank:null}
 ].map(row=>({...row,points:0,solved_count:0,penalty:0,cells:[]})) satisfies components['schemas']['BoardRow'][]
 await page.addInitScript(data=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const original=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const path=new URL(input instanceof Request?input.url:String(input),location.href).pathname
   if (/^\/api\/contests\/[^/]+\/scoreboard(?:\/jury)?$/.test(path)) {
    return Promise.resolve(Response.json({problems:[],rows:path.endsWith('/jury')?data:data.filter(x=>!x.hidden)}))
   }
   return original(input,init)
  }
 },rows)
 await page.goto('/jury/scoreboard')
 const board=page.getByRole('table',{name:'比赛榜单'})
 const hidden=board.getByRole('row').filter({hasText:'隐藏正式队'})
 const unofficial=board.getByRole('row').filter({hasText:'展示队'})
 await expect(hidden).toBeVisible()
 await expect(unofficial).toBeVisible()
 await page.getByRole('checkbox',{name:'显示隐藏队伍'}).uncheck()
 await expect(hidden).toHaveCount(0)
 await expect(unofficial).toBeVisible()
 await page.getByRole('checkbox',{name:'只显示正式队伍'}).check()
 await page.getByRole('checkbox',{name:'显示隐藏队伍'}).check()
 await expect(hidden).toBeVisible()
 await expect(unofficial).toHaveCount(0)
 await page.getByRole('checkbox',{name:'预览公榜'}).check()
 await expect(hidden).toHaveCount(0)
 await expect(board.getByRole('row')).toHaveCount(2)
})
