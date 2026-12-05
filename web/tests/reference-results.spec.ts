import {expect,test} from '@playwright/test'
import type {components} from '../src/api/schema'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers staff reference results by version')

test('jury opens the selected version and reads expected and actual reference outcomes',async({page})=>{
 const version_a='019441d4-0000-7000-8000-000000000080'
 const version_b='019441d4-0000-7000-8000-000000000081'
 const submission='019441d4-0000-7000-8000-000000000090'
 const legacy={testcase_expectations:[],group_score_expectations:[],message_expectations:[],unverified_expectations:[]}
 const references=[
  {...legacy,path:'submissions/accepted/solution.cpp',disposition:'match',expected_verdicts:['AC'],actual_verdict:'AC',submission_id:submission},
  {...legacy,path:'submissions/wrong_answer/bad.cpp',disposition:'mismatch',expected_verdicts:['WA','TLE'],actual_verdict:'AC'},
  {...legacy,path:'submissions/accepted/slow.cpp',disposition:'pending',expected_verdicts:['AC']},
  {...legacy,path:'submissions/accepted/no-language.cpp',disposition:'unavailable',expected_verdicts:['AC']},
  {...legacy,path:'submissions/partially_accepted/zero.cpp',disposition:'match',expected_verdicts:[],actual_verdict:'WA',expected_score:{min:0,max:0},actual_score:0},
  {path:'submissions/partially_accepted/range.cpp',disposition:'unavailable',expected_verdicts:[],actual_verdict:'AC',expected_score:{min:25.5,max:40.75},actual_score:31.125,
   testcase_expectations:[
    {scope:'group-01',testcase_count:3,permitted:['AC','WA'],required:['WA'],disposition:'match'},
    {scope:'group-02',testcase_count:2,permitted:['AC'],disposition:'pending'},
    {scope:null,testcase_count:8,required:['AC'],disposition:'unavailable'},
   ],
   group_score_expectations:[
    {scope:'group-01',group:'score-zero',expected_score:{min:0,max:0},actual_score:0,disposition:'match'},
    {scope:'group-01',group:'score-mismatch',expected_score:{min:2.5,max:4.5},actual_score:1.25,disposition:'mismatch'},
    {scope:'group-02',group:'score-missing',expected_score:{min:10,max:20},actual_score:null,disposition:'unavailable'},
    {scope:'extra-scope',group:null,expected_score:{min:5,max:5},actual_score:null,disposition:'unavailable'},
   ],
   message_expectations:[
    {scope:'group-01',testcase_count:3,disposition:'match'},
    {scope:'group-02',testcase_count:2,disposition:'mismatch'},
    {scope:null,testcase_count:8,disposition:'pending'},
    {scope:'extra-scope',testcase_count:0,disposition:'unavailable'},
   ],
   unverified_expectations:[{scope:'group-01',kind:'judge_message'}],
  },
  {...legacy,path:'submissions/partially_accepted/missing.cpp',disposition:'unavailable',expected_verdicts:[],actual_verdict:'AC',expected_score:{min:30,max:30},actual_score:null},
 ] satisfies components['schemas']['ReferenceResult'][]
 await page.addInitScript(fixture=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const url=input instanceof Request?input.url:String(input)
   const path=new URL(url,location.href).pathname
   const versionRoute=path.match(/^\/api\/problems\/([^/]+)\/versions$/)
   if(versionRoute)return Promise.resolve(Response.json([fixture.version_a,fixture.version_b].map(id=>({
    id,problem_id:versionRoute[1],validation_mode:'default',created_at:'2026-12-03T10:00:00Z',limits:{},manifest_hash:'fixture',testcases:[],
   }))))
   if(/^\/api\/problems\/[^/]+\/materials$/.test(path))return Promise.resolve(Response.json({limits:{},statements:[],attachments:[],samples:[]}))
   const referenceRoute=path.match(/^\/api\/judging\/problems\/[^/]+\/versions\/([^/]+)\/references$/)
   if(referenceRoute)return Promise.resolve(Response.json(referenceRoute[1]===fixture.version_a?fixture.references:[]))
   return fetchOriginal(input,init)
  }
 },{version_a,version_b,references})
 await page.goto('/jury/problems')
 await page.getByRole('button',{name:'加法',exact:true}).click()
 const older=page.getByRole('row').filter({hasText:version_a})
 const next=page.getByRole('row').filter({hasText:version_b})
 await older.getByRole('button',{name:'标程验证结果'}).click()
 const table=page.getByRole('table',{name:'标程判定'})
 const matched=table.getByRole('row').filter({hasText:'submissions/accepted/solution.cpp'})
 await expect(matched).toContainText('符合预期')
 await expect(matched.getByRole('link',{name:'查看提交'})).toHaveAttribute('href','/jury/submissions/'+submission)
 const mismatch=table.getByRole('row').filter({hasText:'submissions/wrong_answer/bad.cpp'})
 await expect(mismatch).toContainText('WA / TLE')
 await expect(mismatch).toContainText('不符合预期')
 await expect(table.getByRole('row').filter({hasText:'submissions/accepted/slow.cpp'}).getByText('判题中',{exact:true})).toBeVisible()
 const missingLegacy=table.getByRole('row').filter({hasText:'submissions/accepted/no-language.cpp'})
 await expect(missingLegacy.getByText('无判定结果',{exact:true})).toBeVisible()
 await expect(matched.getByRole('cell').nth(3)).toHaveText('—')
 await expect(matched.getByRole('cell').nth(4)).toHaveText('—')
 await expect(table.getByRole('columnheader',{name:'预期分数'})).toBeVisible()
 await expect(table.getByRole('columnheader',{name:'实际分数'})).toBeVisible()
 const zero=table.getByRole('row').filter({hasText:'submissions/partially_accepted/zero.cpp'})
 await expect(zero.getByRole('cell').nth(3)).toHaveText('0')
 await expect(zero.getByRole('cell').nth(4)).toHaveText('0')
 const range=table.getByRole('row').filter({hasText:'submissions/partially_accepted/range.cpp'})
 await expect(range.getByRole('cell').nth(3)).toHaveText('[25.5, 40.75]')
 await expect(range.getByRole('cell').nth(4)).toHaveText('31.125')
 await expect(matched.getByText('测试点预期详情',{exact:true})).toHaveCount(0)
 await expect(range.getByText('允许判定：AC / WA',{exact:false})).not.toBeVisible()
 await range.getByText('测试点预期详情',{exact:true}).click()
 const details=range.locator('details')
 const group=details.getByText('group-01',{exact:true}).locator('..')
 await expect(group).toContainText('3 个测试点')
 await expect(group).toContainText('符合预期')
 await expect(group).toContainText('允许判定：AC / WA')
 await expect(group).toContainText('必须出现：WA')
 const exact=group.getByRole('listitem').filter({hasText:'分组 score-zero'})
 await expect(exact).toContainText('预期分数：0 · 实际分数：0')
 await expect(exact).toContainText('符合预期')
 const outOfRange=group.getByRole('listitem').filter({hasText:'分组 score-mismatch'})
 await expect(outOfRange).toContainText('预期分数：[2.5, 4.5] · 实际分数：1.25')
 await expect(outOfRange).toContainText('不符合预期')
 const missing=details.getByRole('listitem').filter({hasText:'分组 score-missing'})
 await expect(missing).toContainText('实际分数：— · 无法核验')
 const unmatched=details.getByText('extra-scope',{exact:true}).locator('..')
 await expect(unmatched).toContainText('未匹配分组')
 await expect(unmatched).toContainText('无法核验')
 await expect(group.getByRole('listitem').filter({hasText:'判题消息 ·'})).toHaveText('判题消息 · 3 个测试点 · 符合预期')
 await expect(group).toContainText('判题消息：未验证')
 const mismatchMessages=details.getByText('group-02',{exact:true}).locator('..').getByRole('listitem').filter({hasText:'判题消息 ·'})
 await expect(mismatchMessages).toHaveText('判题消息 · 2 个测试点 · 不符合预期')
 const pendingMessages=details.getByText('整题',{exact:true}).locator('..').getByRole('listitem').filter({hasText:'判题消息 ·'})
 await expect(pendingMessages).toHaveText('判题消息 · 8 个测试点 · 判题中')
 await expect(unmatched.getByRole('listitem').filter({hasText:'判题消息 ·'})).toHaveText('判题消息 · 0 个测试点 · 无法核验')
 await expect(details.getByText('group-02',{exact:true}).locator('..')).toContainText('判题中')
 await expect(details.getByText('整题',{exact:true}).locator('..')).toContainText('无判定结果')
 const absent=table.getByRole('row').filter({hasText:'submissions/partially_accepted/missing.cpp'})
 await expect(absent.getByRole('cell').nth(3)).toHaveText('30')
 await expect(absent.getByRole('cell').nth(4)).toHaveText('—')
 await expect(absent).toContainText('无判定结果')
 await next.getByRole('button',{name:'标程验证结果'}).click()
 await expect(page.getByText('该版本未包含标程。',{exact:true})).toBeVisible()
 await expect(table).toHaveCount(0)
})
