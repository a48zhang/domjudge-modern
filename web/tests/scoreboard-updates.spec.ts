import {expect,test,type Page} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'focused MSW scoreboard delta cache behavior')

async function fixture(page:Page,role:'public'|'jury'|'team'='public',privateContest=false){
 const jury=role==='jury'
 if(role==='team')await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-team'))
 if(jury)await page.addInitScript(()=>sessionStorage.setItem('domjudge.access','test-jury'))
 await page.goto('/login')
 await expect(page.getByRole('button',{name:'登录',exact:true})).toBeVisible()
 await page.evaluate(async ({hold,privateContest})=>{
  const source='/src/mocks/browser.ts',file='/tests/fixtures/scoreboard-updates.ts'
  const {worker}=await import(source),msw=await import(file)
  if(hold)msw.holdSnapshot()
  if(privateContest)msw.usePrivateContest()
  worker.use(...msw.scoreboardHandlers)
 },{hold:jury,privateContest})
 if(jury){
  await page.getByRole('link',{name:'裁判台',exact:true}).click()
  await page.getByRole('navigation',{name:'裁判导航'}).getByRole('link',{name:'榜单',exact:true}).click()
 }else if(role==='team')await page.getByRole('navigation',{name:'主导航'}).getByRole('link',{name:'队伍',exact:true}).click()
 else await page.getByRole('link',{name:'公榜',exact:true}).click()
 await expect(page.getByRole('status').filter({hasText:'实时事件已连接'})).toBeVisible()
}

const command=(page:Page,name:'swapFirst'|'reset'|'releaseSnapshot'|'disconnect'|'moveAffiliation'|'updateCategory'|'updateTeam'|'moveTeamAffiliation'|'updateTeamCategory')=>page.evaluate(async(name)=>{
 const file='/tests/fixtures/scoreboard-updates.ts'
 ;(await import(file))[name]()
},name)
const state=(page:Page)=>page.evaluate(async()=>{
 const file='/tests/fixtures/scoreboard-updates.ts',fixture=await import(file)
 return {reads:fixture.reads as {view:string;filter:string|null;affiliation?:string|null;staff?:boolean}[],connections:fixture.connections as {view:string|null;baseline:string|null;cursor:string|null;category:string|null;overlay:string|null}[],held:fixture.holdReady as boolean}
})
const categoryId='12345678-1234-4234-8234-123456789abc'
const board=(page:Page)=>page.getByRole('table',{name:'比赛榜单'})
async function verifyFirstTransfer(page:Page){
 const rows=board(page).locator('tbody tr')
 await expect(rows.nth(0)).toContainText('队伍甲')
 await expect(rows.nth(0).locator('td').first()).toHaveText('1')
 await expect(rows.nth(0).locator('span.first')).toHaveCount(1)
 await expect(rows.nth(1)).toContainText('队伍乙')
 await expect(rows.nth(1).locator('td').first()).toHaveText('2')
 await expect(rows.nth(1).locator('span.first')).toHaveCount(0)
}

test('public applies authoritative delta without GET; category reset fetches only its authoritative snapshot',async({page})=>{
 await fixture(page)
 await expect(board(page).locator('tbody tr').first()).toContainText('队伍乙')
 expect((await state(page)).connections[0]).toMatchObject({view:'public',baseline:''})
 await command(page,'swapFirst')
 await verifyFirstTransfer(page)
 await page.waitForTimeout(200)
 expect((await state(page)).reads).toEqual([{view:'public',filter:null}])
 await page.getByRole('combobox',{name:'分组'}).selectOption({label:'分组乙'})
 await expect(board(page).getByText('队伍乙')).toBeVisible()
 await expect(board(page).getByText('队伍甲')).toHaveCount(0)
 await expect.poll(async()=>(await state(page)).connections.at(-1)?.category).toBe(categoryId)
 await command(page,'reset')
 await expect.poll(async()=>(await state(page)).reads).toEqual([
  {view:'public',filter:null},{view:'public',filter:categoryId},{view:'public',filter:categoryId},
 ])
})

test('jury retains a delta racing the first GET and resumes using exact quoted version',async({page})=>{
 await fixture(page,'jury')
 await expect.poll(async()=>(await state(page)).held).toBe(true)
 await command(page,'swapFirst')
 await command(page,'releaseSnapshot')
 await verifyFirstTransfer(page)
 expect((await state(page)).reads).toEqual([{view:'jury',filter:null}])
 await command(page,'disconnect')
 await expect.poll(async()=>(await state(page)).connections.at(-1)?.baseline).toBe('"board-2"')
 expect((await state(page)).connections.at(-1)?.cursor).toBeTruthy()
 await command(page,'reset')
 await expect(board(page).getByText('新快照')).toBeVisible()
 await page.waitForTimeout(200)
 expect((await state(page)).reads).toEqual([{view:'jury',filter:null},{view:'jury',filter:null}])
})


test('affiliation changes patch membership while retaining global rank and first solve',async({page})=>{
 await fixture(page)
 const rows=board(page).locator('tbody tr')
 await expect(rows).toHaveCount(2)
 await page.getByRole('combobox',{name:'机构'}).selectOption({label:'甲校'})
 await expect(rows).toHaveCount(1)
 await expect(rows.first()).toContainText('队伍甲')
 await expect(rows.first().locator('td').first()).toHaveText('2')
 await expect(rows.first().locator('span.first')).toHaveCount(0)
 await command(page,'moveAffiliation')
 await expect(rows).toHaveCount(1)
 await expect(rows.first()).toContainText('队伍乙')
 await expect(rows.first().locator('td').first()).toHaveText('1')
 await expect(rows.first().locator('span.first')).toHaveCount(1)
 await page.waitForTimeout(200)
 expect((await state(page)).reads).toEqual([{view:'public',filter:null}])
})


test('category live delta stays on its exact cache and affiliation remains a local filter',async({page})=>{
 await fixture(page)
 await expect(board(page).getByText('队伍甲')).toBeVisible()
 await command(page,'moveAffiliation')
 await expect.poll(async()=>(await state(page)).reads.length).toBe(1)
 await page.getByRole('combobox',{name:'分组'}).selectOption({label:'分组乙'})
 await expect.poll(async()=>(await state(page)).connections.at(-1)?.category).toBe(categoryId)
 expect((await state(page)).connections.at(-1)?.cursor).toBeTruthy()
 await expect(board(page).getByText('队伍乙')).toBeVisible()
 await expect(board(page).getByText('队伍甲')).toHaveCount(0)
 await page.getByRole('combobox',{name:'机构'}).selectOption({label:'甲校'})
 await expect(board(page).getByText('队伍乙')).toBeVisible()
 await command(page,'updateCategory')
 // The patched row moves out of this affiliation without another board request.
 await expect(board(page).getByText('队伍乙')).toHaveCount(0)
 await page.getByRole('combobox',{name:'机构'}).selectOption({label:'乙校'})
 await expect(board(page).getByText('乙组新成绩')).toBeVisible()
 await expect(board(page).locator('tbody tr').first().locator('td').first()).toHaveText('1')
 await expect(board(page).locator('tbody tr span.first')).toHaveCount(1)
 await command(page,'disconnect')
 await expect.poll(async()=>(await state(page)).connections.at(-1)?.baseline).toBe('"board-3"')
 expect((await state(page)).connections.at(-1)?.category).toBe(categoryId)
 expect((await state(page)).reads).toEqual([{view:'public',filter:null},{view:'public',filter:categoryId}])
})

test('staff previews a private contest through scoped Jury GET without subscribing to Jury deltas',async({page})=>{
 await fixture(page,'jury',true)
 await command(page,'releaseSnapshot')
 await expect(board(page).getByText('队伍乙',{exact:true})).toBeVisible()
 await page.getByRole('combobox',{name:'分组'}).selectOption({label:'分组乙'})
 await expect.poll(async()=>(await state(page)).connections.at(-1)?.category).toBe(categoryId)
 await page.getByRole('checkbox',{name:'预览公榜'}).check()
 await expect.poll(async()=>(await state(page)).connections.at(-1)).toMatchObject({
  view:'jury',category:null,baseline:null,
 })
 await expect(board(page).getByText('队伍乙（公榜）',{exact:true})).toBeVisible()
 await page.getByRole('combobox',{name:'机构'}).selectOption({label:'乙校'})
 await expect.poll(async()=>(await state(page)).reads.filter(read=>read.view==='jury-preview')).toEqual([
  {view:'jury-preview',filter:categoryId,affiliation:null,staff:true},
  {view:'jury-preview',filter:categoryId,affiliation:'school-y',staff:true},
 ])
 expect((await state(page)).reads.filter(read=>read.view==='public')).toEqual([])
 await page.getByRole('checkbox',{name:'预览公榜'}).uncheck()
 await expect(board(page).getByText('队伍乙',{exact:true})).toBeVisible()
 await expect.poll(async()=>(await state(page)).connections.at(-1)?.category).toBe(categoryId)
})

test('Team affiliation keeps the paired stream and preserves ranks and category resumes its independent pair',async({page})=>{
 await fixture(page,'team')
 const mini=page.getByRole('table',{name:'本队榜单'})
 await expect(mini.getByText('队伍甲')).toBeVisible()
 expect((await state(page)).connections[0]).toMatchObject({view:'team',baseline:'',overlay:''})
 await command(page,'updateTeam')
 const own=mini.getByRole('row').nth(1)
 await expect(own).toContainText('甲队新成绩')
 await expect(own.locator('td').first()).toHaveText('1')
 await expect(own.locator('span.first')).toHaveCount(1)
 await page.getByRole('navigation',{name:'队伍导航'}).getByRole('link',{name:'榜单'}).click()
 await expect(board(page).getByText('甲队新成绩')).toBeVisible()
 expect((await state(page)).connections).toHaveLength(1)
 await command(page,'disconnect')
 await expect.poll(async()=>(await state(page)).connections.at(-1)).toMatchObject({
  view:'team',baseline:'"board-2"',overlay:'"team-overlay-2"',
 })
 expect((await state(page)).connections.at(-1)?.cursor).toBeTruthy()
 expect((await state(page)).reads).toEqual([{view:'team-projection',filter:null}])

 const before=await state(page)
 await page.getByRole('combobox',{name:'机构'}).selectOption({label:'乙校'})
 const other=board(page).getByRole('row').filter({hasText:'队伍乙'})
 await expect(other.locator('td').first()).toHaveText('2')
 await expect(board(page).getByText('甲队新成绩')).toHaveCount(0)
 await command(page,'moveTeamAffiliation')
 await expect(other).toHaveCount(0)
 expect((await state(page)).connections).toEqual(before.connections)
 expect((await state(page)).reads).toEqual(before.reads)

 await page.getByRole('combobox',{name:'机构'}).selectOption({label:'全部机构'})
 await expect(board(page).getByText('改属甲校的乙队')).toBeVisible()
 await page.getByRole('combobox',{name:'分组',exact:true}).selectOption(categoryId)
 const group=board(page).getByRole('row').filter({hasText:'队伍乙'})
 await expect(group.locator('td').first()).toHaveText('1')
 await expect(group.locator('span.first')).toHaveCount(1)
 await expect(board(page).getByText('甲队新成绩')).toHaveCount(0)
 await expect.poll(async()=>(await state(page)).connections.at(-1)).toMatchObject({
  view:'team',category:categoryId,baseline:'',overlay:'',
 })
 await command(page,'updateTeamCategory')
 await expect(board(page).getByText('乙组新成绩')).toBeVisible()
 await command(page,'disconnect')
 await expect.poll(async()=>(await state(page)).connections.at(-1)).toMatchObject({
  view:'team',category:categoryId,baseline:'"category-board-2"',overlay:'"category-overlay-2"',
 })
 const expectedReads=[{view:'team-projection',filter:null},{view:'team-projection',filter:categoryId}]
 expect((await state(page)).reads).toEqual(expectedReads)
 await page.getByRole('combobox',{name:'分组',exact:true}).selectOption('')
 await expect(board(page).getByText('甲队新成绩')).toBeVisible()
 await expect(board(page).getByText('乙组新成绩')).toHaveCount(0)
 await expect.poll(async()=>(await state(page)).connections.at(-1)).toMatchObject({
  view:'team',category:null,baseline:'"board-3"',overlay:'"team-overlay-3"',
 })
})
