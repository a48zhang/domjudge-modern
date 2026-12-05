const assert=require('node:assert/strict')
const fs=require('node:fs')
const path=require('node:path')
const {chromium}=require(process.env.TEAM_VIEW_PLAYWRIGHT||path.resolve(process.env.TEAM_VIEW_BUILD,'../node_modules/@playwright/test'))
const env=process.env
const own=env.TEAM_VIEW_OWN_ID,other=env.TEAM_VIEW_OTHER_ID
const base=env.TEAM_VIEW_CDS+'/api/contests/'+env.CDS_CONTEST_ID
const origins=new Set([env.TEAM_VIEW_COACH,env.TEAM_VIEW_DISPLAY])
const root=env.TEAM_VIEW_EVIDENCE
const urls={
 own:'https://teamview-media.invalid/own-camera.m3u8',
 other:'https://teamview-media.invalid/other-desktop.m3u8',
 added:'https://teamview-media.invalid/new-own-desktop.m3u8'
}
const state={}
function save(){fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(state,null,2)+'\n')}
function basic(view){
 if(view==='anonymous')return {}
 const token=view==='coach'?env.TEAM_VIEW_COACH_TOKEN:env.CDS_PRESENTATION_TOKEN
 return {Authorization:'Basic '+Buffer.from(view+':'+token).toString('base64')}
}
async function get(url,view){
 const r=await fetch(url,{headers:basic(view),signal:AbortSignal.timeout(6000)})
 assert.equal(r.status,200,`${view}: ${url}, ${r.status}`)
 return r.text()
}
function requireRef(team,key,href){
 assert.equal(team[key]?.[0]?.href,href)
 assert.equal(team[key]?.[0]?.mime,'application/vnd.apple.mpegurl')
}
async function main(){
 for(const role of ['anonymous','coach','display']){
   const [teamText,feed]=await Promise.all([get(base+'/teams',role),get(base+'/event-feed?once=true&types=teams',role)])
   const teams=JSON.parse(teamText), ownTeam=teams.find(t=>t.id===own),otherTeam=teams.find(t=>t.id===other)
   assert(otherTeam,'fixture contains the second team')
   for(const text of [teamText,feed]){
     assert(!text.includes(urls.other),role+' other private reference')
     assert.equal(text.includes(urls.own),role==='coach',role+' own private reference')
   }
   if(role==='coach')requireRef(ownTeam,'webcam',urls.own)
   state[role+'SnapshotAndNdjson']='passed';save()
 }
 const browser=await chromium.launch({executablePath:env.CHROMIUM_PATH})
 const blocked=[]
 try{
  const context=await browser.newContext()
  await context.route('**/*',route=>{
   const url=new URL(route.request().url())
   if(origins.has(url.origin)||['data:','blob:'].includes(url.protocol))return route.continue()
   blocked.push(url.origin+url.pathname)
   return route.abort()
  })
  const coach=await context.newPage(),display=await context.newPage()
  for(const [page,origin,mode] of [[coach,env.TEAM_VIEW_COACH,'coach'],[display,env.TEAM_VIEW_DISPLAY,'display']]){
   page.on('pageerror',e=>fs.appendFileSync(path.join(root,mode+'-browser-errors.txt'),String(e)+'\n'))
   let r=await page.goto(origin+'/scoreboard',{timeout:20_000})
   assert.equal(r?.status(),200,mode+' official scoreboard')
   await page.getByText('Fixture Team',{exact:true}).first().waitFor({timeout:12_000})
   await page.getByText('Frozen Fixture Team',{exact:true}).first().waitFor({timeout:12_000})
   await page.getByText('Solved',{exact:true}).first().waitFor({timeout:12_000})
   await page.screenshot({path:path.join(root,mode+'-scoreboard.png')})
   r=await page.goto(origin+'/team/'+own,{timeout:20_000})
   assert.equal(r?.status(),200,mode+' official team details')
   await page.getByRole('link',{name:'Fixture Team',exact:true}).waitFor()
   assert.equal(await page.getByRole('link',{name:'Webcam',exact:true}).count(),mode==='coach'?1:0)
   assert.equal(await page.getByRole('link',{name:'Desktop',exact:true}).count(),0)
   await page.screenshot({path:path.join(root,mode+'-own-team-before.png')})
   r=await page.goto(origin+'/team/'+other,{timeout:20_000})
   assert.equal(r?.status(),200)
   await page.getByRole('link',{name:'Frozen Fixture Team',exact:true}).waitFor()
   assert.equal(await page.getByRole('link',{name:'Desktop',exact:true}).count(),0)
   assert.equal(await page.getByRole('link',{name:'Webcam',exact:true}).count(),0)
   state[mode+'OfficialScoreboardAndTeam']='passed';save()
  }
  const coachStream=coach.waitForRequest(r=>r.url()===env.TEAM_VIEW_COACH+'/api/events',{timeout:12_000})
  await coach.goto(env.TEAM_VIEW_COACH+'/team/'+own)
  await coachStream
  await display.goto(env.TEAM_VIEW_DISPLAY+'/team/'+own)
  const noPresent=await display.getByRole('link',{name:'Desktop',exact:true}).count()
  assert.equal(noPresent,0,'presentation client should start without Desktop')
  let coachNavs=0
  coach.on('framenavigated',frame=>{if(frame===coach.mainFrame())coachNavs++})
  const response=await fetch(env.TEAM_VIEW_CDS+'/api/cds/contests/'+env.CDS_CONTEST_ID+'/media',{
   method:'POST',headers:{Authorization:'Bearer '+env.CDS_ADMIN_TOKEN,'Content-Type':'application/json'},
   body:JSON.stringify({kind:'desktop_stream',owner_ref:own,name:'Fixture update',url:urls.added,public:false}),
  })
  assert.equal(response.status,201,'private link registration')
  await coach.getByRole('link',{name:'Desktop',exact:true}).waitFor({timeout:12_000})
  assert.equal(coachNavs,0,'official client should apply the private event without page navigation')
  assert.equal(await display.getByRole('link',{name:'Desktop',exact:true}).count(),0)
  assert(!(await get(base+'/event-feed?once=true&types=teams','anonymous')).includes(urls.added))
  assert((await get(base+'/event-feed?once=true&types=teams','coach')).includes(urls.added))
  await coach.screenshot({path:path.join(root,'coach-own-team-after.png')})
  await display.screenshot({path:path.join(root,'display-own-team-after.png')})
  state.livePrivateProjectionIntoOfficialClient='passed'
 }finally{
  state.blockedNonFixtureBrowserRequests=blocked
  state.externalMediaRequests=blocked.filter(url=>url.includes('teamview-media.invalid')).length
  save()
  await browser.close()
 }
 assert.equal(state.externalMediaRequests,0,'verification must not open or request any camera media')
 console.log(JSON.stringify(state,null,2))
}
main().catch(e=>{state.error=String(e);save();console.error(e);process.exitCode=1})
