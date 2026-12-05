import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture checks the jury problem metadata editor')

test('jury edits metadata without changing the active package',async({page})=>{
 const id='019441d4-0000-7000-8000-000000000099'
 const version='019441d4-0000-7000-8000-000000000080'
 const metadata={name:'加法（修订）',external_id:'sum-revised',visibility:'public'}
 await page.addInitScript(({id,version})=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  let problem={id,active_version_id:version,name:'加法',external_id:'sum',visibility:'private'}
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const path=new URL(request.url).pathname
   if(path==='/api/problems'&&request.method==='GET')return Response.json([problem])
   if(path==='/api/problems/'+id&&request.method==='PUT'){
    const body=await request.json()
    if(Object.keys(body).sort().join(',')!=='external_id,name,visibility'||body.name!=='加法（修订）'||body.external_id!=='sum-revised'||body.visibility!=='public')return new Response('Unexpected metadata payload',{status:400})
    problem={...problem,...body}
    return Response.json(problem)
   }
   if(path==='/api/problems/'+id+'/versions')return Response.json([])
   if(path==='/api/problems/'+id+'/materials')return Response.json({limits:{},statements:[],attachments:[],samples:[]})
   return fetchOriginal(input,init)
  }
 },{id,version})
 await page.goto('/jury/problems')
 await page.getByRole('button',{name:'加法',exact:true}).click()
 const name=page.getByLabel('题目名称',{exact:true})
 const external=page.getByLabel('外部 ID',{exact:true})
 const visibility=page.getByLabel('可见性',{exact:true})
 await expect(name).toHaveValue('加法')
 await expect(external).toHaveValue('sum')
 await expect(visibility).toHaveValue('private')
 await name.fill(metadata.name)
 await external.fill(metadata.external_id)
 await visibility.selectOption(metadata.visibility)
 await page.getByRole('button',{name:'保存题目信息'}).click()
 const row=page.getByRole('row').filter({hasText:metadata.name})
 await expect(row).toContainText('public')
 await expect(row).toContainText(version)
})
