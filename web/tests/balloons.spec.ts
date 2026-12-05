import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers balloon rendering and filters')

test('jury combines problem color and seating filters and sees the server first-solve mark',async({page})=>{
 const identifiers={contest_id:'019441d4-0000-7000-8000-000000000001',problem_id:'019441d4-0000-7000-8000-000000000002'}
 const fixture=[
  {...identifiers,id:'019441d4-0000-7000-8000-000000000010',team_id:'019441d4-0000-7000-8000-000000000020',team_name:'北区普通队',location:'北区 1',problem_label:'A',color:'#dc2626',first_to_solve:false,delivered_at:null},
  {...identifiers,id:'019441d4-0000-7000-8000-000000000011',team_id:'019441d4-0000-7000-8000-000000000021',team_name:'东区一血队',location:'东区 1',problem_label:'A',color:'#dc2626',first_to_solve:true,delivered_at:null},
  {...identifiers,id:'019441d4-0000-7000-8000-000000000012',team_id:'019441d4-0000-7000-8000-000000000022',problem_id:'019441d4-0000-7000-8000-000000000003',team_name:'东区蓝题队',location:'东区 2',problem_label:'B',color:'#2563eb',first_to_solve:false,delivered_at:null},
 ] satisfies components['schemas']['BalloonDto'][]
 await page.addInitScript(data=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const url=input instanceof Request?input.url:String(input)
   return /^\/api\/contests\/[^/]+\/balloons$/.test(new URL(url,location.href).pathname)
    ?Promise.resolve(Response.json(data)):fetchOriginal(input,init)
  }
 },fixture)
 await page.goto('/jury/balloons')
 const table=page.getByRole('table',{name:'气球发放'})
 const first=table.getByRole('row').filter({hasText:'东区一血队'})
 await expect(first.getByText('一血',{exact:true})).toBeVisible()
 await expect(table.getByRole('row').filter({hasText:'北区普通队'}).getByText('一血',{exact:true})).toHaveCount(0)
 await page.getByRole('combobox',{name:'题色'}).selectOption('#dc2626')
 await expect(table.getByRole('row')).toHaveCount(3)
 await expect(table.getByText('东区蓝题队')).toHaveCount(0)
 await page.getByRole('textbox',{name:'座位区'}).fill('东区')
 await expect(table.getByRole('row')).toHaveCount(2)
 await expect(first.getByRole('button',{name:'标记发放'})).toBeVisible()
})
