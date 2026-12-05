import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'mock-only UI fixture')
const id='019441d4-0000-7000-8000-000000000070'

test('jury reads the selected persisted diagnostics without preloading artifacts',async({page})=>{
 const requests:string[]=[]
 page.on('request',request=>{if(request.url().includes('/diagnostics/'))requests.push(request.url())})
 await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-jury'))
 await page.goto('/jury/submissions/'+id)
 const runs=page.getByRole('table',{name:'测试点运行结果'})
 await expect(runs.getByRole('row').filter({hasText:'secret-07'})).toContainText('48')
 expect(requests).toHaveLength(0)
 await runs.getByRole('button',{name:'secret-07 对比输出'}).click()
 await expect(page.getByLabel('对比输出',{exact:true})).toContainText('expected <mark>42</mark>')
 await runs.getByRole('button',{name:'secret-07 校验器日志'}).click()
 await expect(page.getByLabel('校验器日志',{exact:true})).toContainText('wrong newline')
 await runs.getByRole('button',{name:'secret-07 交互记录'}).click()
 await expect(page.getByLabel('交互记录',{exact:true})).toContainText('contestant > 14')
 expect(requests.map(url=>url.split('/').at(-1))).toEqual(['compare','validator','interaction'])
 await page.getByRole('button',{name:'关闭诊断'}).click()
 await expect(page.getByLabel('交互记录',{exact:true})).toHaveCount(0)
})

test('contestant expands only the sample timing and verdict supplied by the server',async({page})=>{
 await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-team'))
 await page.goto('/team/submissions/'+id)
 const sample=page.getByRole('table',{name:'样例运行结果'})
 await expect(sample).toBeHidden()
 await page.getByText('展开样例运行详情').click()
 await expect(sample).toBeVisible()
 await expect(sample.getByRole('row').filter({hasText:'样例 1'})).toContainText('19')
 await expect(sample.getByRole('columnheader',{name:'内存 KiB'})).toHaveCount(0)
 await expect(page.getByText('secret-07')).toHaveCount(0)
 await expect(page.getByRole('button',{name:/对比输出|校验器日志|交互记录/})).toHaveCount(0)
})
