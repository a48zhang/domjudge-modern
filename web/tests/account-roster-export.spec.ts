import {test,expect} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers the roster export control and browser download')

test('administrator downloads the selected contest roster with its empty password column',async({page})=>{
 const roster='accounts\t1\nteam\t示例队\tdemo-team\t\n'
 await page.addInitScript(tsv=>{
  const admin=!new URL(location.href).searchParams.has('jury')
  sessionStorage.setItem('domjudge.access',admin?'test-admin':'test-jury')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(admin&&path==='/api/identity/me')return Promise.resolve(Response.json({user_id:'admin',roles:['admin']}))
   if(/^\/api\/contests\/[^/]+\/(teams|categories|affiliations)$/.test(path))return Promise.resolve(Response.json([]))
   if(/^\/api\/contests\/[^/]+\/accounts\.tsv$/.test(path)&&request.method==='GET'){
    if(request.headers.get('authorization')!=='Bearer test-admin')return Promise.resolve(new Response(null,{status:403}))
    return Promise.resolve(new Response(tsv,{headers:{'Content-Type':'text/tab-separated-values; charset=utf-8','Content-Disposition':'attachment; filename=accounts.tsv'}}))
   }
   return fetchOriginal(input,init)
  }
 },roster)
 await page.goto('/jury/teams')
 await page.getByRole('combobox',{name:'数据类型'}).selectOption('accounts')
 await expect(page.getByText('账号 TSV 的密码列留空。',{exact:true})).toBeVisible()
 const downloadReady=page.waitForEvent('download')
 await page.getByRole('button',{name:'导出账号 TSV',exact:true}).click()
 const result=await downloadReady
 expect(result.suggestedFilename()).toBe('accounts.tsv')
 const stream=await result.createReadStream()
 const chunks:Buffer[]=[]
 for await(const chunk of stream)chunks.push(Buffer.from(chunk))
 expect(Buffer.concat(chunks).toString('utf8')).toBe(roster)
 await page.goto('/jury/teams?jury')
 await expect(page.getByRole('combobox',{name:'数据类型'}).getByRole('option',{name:'账号',exact:true})).toHaveCount(0)
 await expect(page.getByRole('button',{name:'导出账号 TSV',exact:true})).toHaveCount(0)
})

test('administrator sees only generated passwords returned for the current account import',async({page})=>{
 const fixture='accounts\t1\nteam\t甲队\tnew-team\t\nteam\t乙队\tknown-team\tfixture-provided\n'
 await page.addInitScript(()=>{
  sessionStorage.setItem('domjudge.access','test-admin')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/identity/me')return Promise.resolve(Response.json({user_id:'admin',roles:['admin']}))
   if(/^\/api\/contests\/[^/]+\/(teams|categories|affiliations)$/.test(path))return Promise.resolve(Response.json([]))
   if(/^\/api\/contests\/[^/]+\/accounts\.tsv$/.test(path)&&request.method==='POST'){
    return Promise.resolve(Response.json([
     {user:{username:'new-team'},generated_password:'fixture-generated-31'},
     {user:{username:'known-team'},generated_password:null},
    ],{status:201}))
   }
   return fetchOriginal(input,init)
  }
 })
 await page.goto('/jury/teams')
 await page.getByRole('combobox',{name:'数据类型'}).selectOption('accounts')
 await page.locator('input[type=file]').setInputFiles({
  name:'accounts.tsv',mimeType:'text/tab-separated-values',buffer:Buffer.from(fixture),
 })
 await page.getByRole('button',{name:'导入',exact:true}).click()
 const receipt=page.getByRole('region',{name:'本次导入生成的密码'})
 await expect(receipt.getByText('new-team',{exact:true})).toBeVisible()
 await expect(receipt.getByText('fixture-generated-31',{exact:true})).toBeVisible()
 await expect(receipt.getByText('known-team',{exact:true})).toHaveCount(0)
 await page.reload()
 await page.getByRole('combobox',{name:'数据类型'}).selectOption('accounts')
 await expect(receipt).toHaveCount(0)
})
