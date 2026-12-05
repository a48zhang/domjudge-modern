import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'fixture covers roster management and exact replacing team payload')

test('jury edits roster names and metadata without unlinking the team account',async({page})=>{
 const fixture={
  userId:'019441d4-0000-7000-8000-000000000010',
  teamId:'019441d4-0000-7000-8000-000000000011',
  categoryId:'019441d4-0000-7000-8000-000000000012',
  affiliationId:'019441d4-0000-7000-8000-000000000013',
  newCategoryId:'019441d4-0000-7000-8000-000000000014',
 }
 await page.addInitScript(fixture=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  const fetchOriginal=window.fetch.bind(window)
  const rows:Record<string,Record<string,unknown>[]>={
   teams:[{id:fixture.teamId,external_id:'bound-team',name:'原队名',user_id:fixture.userId,location:'A-01',category_id:fixture.categoryId,affiliation_id:fixture.affiliationId}],
   categories:[{id:fixture.categoryId,external_id:'open',name:'公开组',color:'#123456',hidden:true,unofficial:false}],
   affiliations:[{id:fixture.affiliationId,external_id:'uni',name:'测试大学',short_name:'测大'}],
  }
  window.fetch=async(input,init)=>{
   const request=input instanceof Request?input:new Request(new URL(input,location.href),init)
   const match=new URL(request.url).pathname.match(/^\/api\/contests\/([^/]+)\/(teams|categories|affiliations)$/)
   if(!match)return fetchOriginal(input,init)
   const [,contest,kind]=match,collection=rows[kind]
   if(request.headers.get('authorization')!=='Bearer test-jury')return new Response(null,{status:403})
   if(request.method==='GET')return Response.json(collection.map(row=>({...row,contest_id:contest})))
   if(request.method==='PUT'){
    const body=await request.json()
    if(kind==='teams'){
     if(body.external_id!=='bound-team'||body.user_id!==fixture.userId||body.affiliation_id!==fixture.affiliationId||body.location!=='A-01'||body.category_id!==null)
      return Response.json({message:'replacement changed an untouched team field'},{status:400})
    }
    const index=collection.findIndex(row=>row.external_id===body.external_id)
    const changed={...body,id:collection[index]?.id??fixture.newCategoryId,contest_id:contest}
    if(index<0)collection.push(changed)
    else collection[index]=changed
    return Response.json(changed)
   }
   return new Response(null,{status:405})
  }
 },fixture)
 await page.goto('/jury/teams')
 const teams=page.getByRole('table',{name:'队伍名单',exact:true})
 await expect(teams.getByRole('row').filter({hasText:'原队名'})).toContainText('公开组')
 await expect(teams.getByRole('row').filter({hasText:'原队名'})).toContainText('测试大学')
 await page.getByRole('textbox',{name:'外部 ID',exact:true}).fill('bound-team')
 await expect(page.getByRole('button',{name:'保存队伍',exact:true})).toBeDisabled()
 await page.getByRole('button',{name:'编辑队伍 原队名',exact:true}).click()
 await expect(page.getByRole('textbox',{name:'外部 ID',exact:true})).toHaveAttribute('readonly','')
 await expect(page.getByRole('combobox',{name:'队伍分组',exact:true})).toHaveValue(fixture.categoryId)
 await expect(page.getByRole('combobox',{name:'队伍机构',exact:true})).toHaveValue(fixture.affiliationId)
 await page.getByRole('textbox',{name:'队名',exact:true}).fill('改名队伍')
 await page.getByRole('combobox',{name:'队伍分组',exact:true}).selectOption('')
 await page.getByRole('button',{name:'保存队伍',exact:true}).click()
 await expect(teams.getByRole('row').filter({hasText:'改名队伍'})).toContainText('测试大学')
 await expect(teams.getByRole('row').filter({hasText:'改名队伍'})).not.toContainText('公开组')
 await page.getByRole('button',{name:'编辑分组 公开组',exact:true}).click()
 await expect(page.getByRole('checkbox',{name:'隐藏分组'})).toBeChecked()
 await page.getByRole('checkbox',{name:'非正式分组'}).check()
 await page.getByRole('textbox',{name:'分组颜色'}).fill('#abcdef')
 await page.getByRole('button',{name:'保存分组',exact:true}).click()
 const categories=page.getByRole('table',{name:'队伍分组',exact:true})
 const open=categories.getByRole('row').filter({hasText:'公开组'})
 await expect(open).toContainText('隐藏、非正式')
 await expect(open).toContainText('#abcdef')
 await page.getByRole('textbox',{name:'分组外部 ID'}).fill('guest')
 await page.getByRole('textbox',{name:'分组名称'}).fill('访客组')
 await page.getByRole('button',{name:'保存分组',exact:true}).click()
 await expect(categories.getByRole('row').filter({hasText:'访客组'})).toBeVisible()
 await page.getByRole('button',{name:'编辑机构 测试大学',exact:true}).click()
 await expect(page.getByRole('textbox',{name:'机构简称'})).toHaveValue('测大')
 await page.getByRole('textbox',{name:'机构名称'}).fill('测试学院')
 await page.getByRole('button',{name:'保存机构',exact:true}).click()
 await expect(teams.getByRole('row').filter({hasText:'改名队伍'})).toContainText('测试学院')
})
