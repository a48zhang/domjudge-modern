import {test,expect} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'mock-only coverage')

test('public standings are visible and team page requires login',async({page})=>{
 await page.goto('/public/scoreboard')
 await expect(page.getByRole('table',{name:'比赛榜单'})).toContainText('演示队')
 await page.goto('/team')
 await expect(page.getByRole('main').getByRole('link',{name:'登录'})).toBeVisible()
})

test('contestant submits a scoped private problem by its short label and name',async({page})=>{
 // The private problem is absent from the global catalog, even though its contest publishes it.
 await page.addInitScript(()=>{
  const original=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   return new URL(request.url).pathname==='/api/problems'?Promise.resolve(Response.json([])):original(input,init)
  }
 })
 await page.goto('/login')
 await page.getByRole('textbox',{name:'用户名'}).fill('team')
 await page.getByLabel('密码').fill('demo')
 await page.getByRole('button',{name:'登录',exact:true}).click()
 await expect(page).toHaveURL(/\/team$/)
 await expect(page.getByRole('table',{name:'本队榜单'})).toContainText('演示队')
 await page.getByRole('combobox',{name:'提交题目',exact:true}).selectOption({label:'A · 加法'})
 await page.locator('input[type=file]').setInputFiles({name:'sum.cpp',mimeType:'text/x-c++src',buffer:Buffer.from('int main() {}')})
 await expect(page.getByRole('combobox',{name:'语言',exact:true}).locator('option:checked')).toHaveText('C++')
 await page.getByRole('button',{name:'提交',exact:true}).click()
 await expect(page.getByText('提交已受理。')).toBeVisible()
 await page.getByRole('link',{name:'019441d4',exact:true}).click()
 await page.getByRole('button',{name:'sum.cpp'}).click()
 await expect(page.getByLabel('源码',{exact:true})).toHaveText('int main() {}')
 const nativeUrl=new URL(page.url()).pathname.replace('/team/submissions/','/team/submission/')
 await page.goto(nativeUrl)
 await expect(page.getByRole('heading',{name:'提交详情'})).toBeVisible()
})
