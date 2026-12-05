import {http,HttpResponse} from 'msw'
import type {components} from '../../src/api/schema'
import type {ScoreboardPatch} from '../../src/features/contest/scoreboard-patch'

type Board=components['schemas']['Board']
export const categoryId='12345678-1234-4234-8234-123456789abc'
const v1='"board-1"',v2='"board-2"',v3='"board-3"'
const row=(team_id:string,name:string,rank:number,first:boolean):Board['rows'][number]=>({
 team_id,name,rank,points:0,penalty:0,hidden:false,unofficial:false,solved_count:1,
 cells:[{attempts:1,pending:0,solved:true,score:1,time:5,first_to_solve:first}],
})
const a={...row('A','队伍甲',2,false),affiliation_id:'school-x'}
const b={...row('B','队伍乙',1,true),affiliation_id:'school-y'}
const changedA={...a,rank:1,cells:row('A','队伍甲',1,true).cells}
const changedB={...b,rank:2,cells:row('B','队伍乙',2,false).cells}
const categoryV1='"category-board-1"',categoryV2='"category-board-2"'
let categoryOverlayVersion='"category-overlay-1"',categoryVersion=categoryV1
let categoryRow={...b,rank:1}
let overlayVersion='"team-overlay-1"',own=a
let board:Board={rows:[b,a],problems:[{id:'p',label:'A'}]},version=v1
let stream:ReadableStreamDefaultController<Uint8Array>
let resume:(()=>void)|undefined
let hold:Promise<void>|undefined
let sequence=1
const encoder=new TextEncoder()
export let holdReady=false
let privateContest=false
export const usePrivateContest=()=>{privateContest=true}
export const reads:{view:string;filter:string|null;affiliation?:string|null;staff?:boolean}[]=[]
export const connections:{view:string|null;baseline:string|null;cursor:string|null;category:string|null;overlay:string|null}[]=[]
export function holdSnapshot(){hold=new Promise<void>(resolve=>{resume=resolve})}
export function releaseSnapshot(){resume?.();holdReady=false}
function send(update:Record<string,unknown>){
 const token='019441d4-0000-7000-8000-'+String(sequence++).padStart(12,'0')
 stream.enqueue(encoder.encode(`id: ${token}\nevent: update\ndata: ${JSON.stringify({sections:['scoreboard'],token,scoreboard_incremental:true,...update})}\n\n`))
}
export function swapFirst(){
 const patch:ScoreboardPatch={base:v1,next:v2,upserts:[changedA,changedB],remove:[],placement:[['A',1],['B',2]]}
 board={...board,rows:[changedA,changedB]}
 version=v2
 send({scoreboard_updates:[{kind:'patch',patch}]})
}
export function updateTeam(){
 const patch:ScoreboardPatch={base:v1,next:v2,upserts:[changedA,changedB],remove:[],placement:[['A',1],['B',2]]}
 board={...board,rows:[changedA,changedB]}
 own={...changedA,name:'甲队新成绩'}
 version=v2
 overlayVersion='"team-overlay-2"'
 send({team_scoreboard_update:{
  kind:'pair',baseline_from:v1,baseline_version:version,baseline_patches:[patch],
  overlay_version:overlayVersion,overlay:{remove:0,insert:0,own,shift:null,clear_firsts:[]},
 }})
}
export function moveTeamAffiliation(){
 const moved={...changedB,name:'改属甲校的乙队',affiliation_id:'school-x'}
 const patch:ScoreboardPatch={base:v2,next:v3,upserts:[moved],remove:[]}
 board={...board,rows:[changedA,moved]}
 version=v3
 overlayVersion='"team-overlay-3"'
 send({team_scoreboard_update:{
  kind:'pair',baseline_from:v2,baseline_version:version,baseline_patches:[patch],
  overlay_version:overlayVersion,overlay:{remove:0,insert:0,own,shift:null,clear_firsts:[]},
 }})
}
export function updateTeamCategory(){
 categoryRow={...categoryRow,name:'乙组新成绩'}
 const patch:ScoreboardPatch={base:categoryV1,next:categoryV2,upserts:[categoryRow],remove:[]}
 categoryVersion=categoryV2
 categoryOverlayVersion='"category-overlay-2"'
 send({team_scoreboard_update:{
  kind:'pair',baseline_from:categoryV1,baseline_version:categoryVersion,baseline_patches:[patch],
  overlay_version:categoryOverlayVersion,overlay:null,
 }})
}
export function updateCategory(){
 const updated={...b,name:'乙组新成绩',rank:1}
 const patch:ScoreboardPatch={base:v2,next:v3,upserts:[updated],remove:[]}
 board={...board,rows:[updated,a]}
 version=v3
 send({scoreboard_updates:[{kind:'patch',patch}]})
}
export function reset(){
 board={...board,rows:[{...changedA,name:'新快照'},changedB]}
 version=v3
 send({scoreboard_updates:[{kind:'reset',version}]})
}
export function disconnect(){stream.close()}
export function moveAffiliation(){
 const movedIn={...b,affiliation_id:'school-x'},movedOut={...a,affiliation_id:'school-y'}
 const patch:ScoreboardPatch={base:v1,next:v2,upserts:[movedIn,movedOut],remove:[]}
 board={...board,rows:[movedIn,movedOut]}
 version=v2
 send({scoreboard_updates:[{kind:'patch',patch}]})
}

function readBoard(view:string){
 return async({request}:{request:Request})=>{
  const query=new URL(request.url).searchParams
  const filter=query.get('category'),affiliation=query.get('affiliation')
  const preview=view==='jury'&&query.get('public_preview')==='true'
  const staff=request.headers.get('Authorization')==='Bearer test-jury'
  reads.push(preview?{view:'jury-preview',filter,affiliation,staff}:{view,filter:filter??affiliation})
  if((privateContest&&view==='public')||(preview&&!staff))return HttpResponse.json({message:'榜单不可见'},{status:403})
  const selected={...board,rows:board.rows.filter(row=>
   (!filter||row.team_id==='B')&&(!affiliation||row.affiliation_id===affiliation))
   .map(row=>preview?{...row,name:row.name+'（公榜）'}:row)}
  const response=HttpResponse.json(selected,{headers:preview?{'Cache-Control':'private, no-store'}:{etag:version}})
  if(hold){
   const pending=hold
   hold=undefined
   holdReady=true
   await pending
  }
  return response
 }
}
export const scoreboardHandlers=[
 http.get("/api/judging/hosts",()=>HttpResponse.json([])),
 http.get("/api/judging/errors",()=>HttpResponse.json([])),
 http.get('/api/contests/:id/updates',({request})=>{
  const query=new URL(request.url).searchParams
  connections.push({view:query.get('view'),baseline:query.get('scoreboard_version'),cursor:query.get('since_token'),category:query.get('scoreboard_category'),overlay:query.get('team_overlay_version')})
  return new HttpResponse(new ReadableStream<Uint8Array>({start(controller){stream=controller;controller.enqueue(encoder.encode(': ready\n\n'))}}),{headers:{'Content-Type':'text/event-stream'}})
 }),
 http.get('/api/contests/:id/scoreboard',readBoard('public')),
 http.get('/api/contests/:id/scoreboard/jury',readBoard('jury')),
 http.get('/api/contests/:id/scoreboard/team',readBoard('team')),
 http.get('/api/contests/:id/scoreboard/team/projection',({request})=>{
  const filter=new URL(request.url).searchParams.get('category')
  reads.push({view:'team-projection',filter})
  if(filter===categoryId)return HttpResponse.json({
   baseline:{...board,rows:[categoryRow]},baseline_version:categoryVersion,
   overlay_version:categoryOverlayVersion,overlay:null,
  })
  const position=board.rows.findIndex(row=>row.team_id==='A')
  return HttpResponse.json({baseline:board,baseline_version:version,overlay_version:overlayVersion,
   overlay:{remove:position,insert:position,own,shift:null,clear_firsts:[]}})
 }),
 http.get('/api/contests/:id/scoreboard/filters',()=>HttpResponse.json({categories:[{id:categoryId,name:'分组乙'}],affiliations:[{id:'school-x',name:'甲校'},{id:'school-y',name:'乙校'}]})),
]
