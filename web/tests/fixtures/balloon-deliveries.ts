import {http,HttpResponse} from 'msw'
import type {components} from '../../src/api/schema'

const contest='019441d4-0000-7000-8000-000000000001'
const problem='019441d4-0000-7000-8000-000000000002'
const makeRow=(suffix:string,name:string,delivered_at:string|null=null):components['schemas']['BalloonDto']=>({
 id:'019441d4-0000-7000-8000-0000000000'+suffix,
 team_id:'019441d4-0000-7000-8000-0000000001'+suffix,
 contest_id:contest,problem_id:problem,team_name:name,problem_label:'A',location:'A-1',color:null,first_to_solve:false,delivered_at,
})
const alpha=makeRow('10','远端发放'),bravo=makeRow('11','本机发放'),old=makeRow('19','较早已发放','2026-12-04T10:00:00.000800+00:00')
const rows=[alpha,bravo,old]
type Frame=components['schemas']['UpdateFrame']
const encoder=new TextEncoder()
let stream:ReadableStreamDefaultController<Uint8Array>
let sequence=1
export let balloonReads=0
export let directDeliveries=0
let nextSnapshot:Promise<void>|undefined
let releaseSnapshot:(()=>void)|undefined
export function holdNextSnapshot(){
 nextSnapshot=new Promise(resolve=>{releaseSnapshot=resolve})
}
export function resumeSnapshot(){
 releaseSnapshot?.()
}

function push(body:Omit<Frame,'token'>){
 const token='019441d4-0000-7000-8000-'+String(sequence++).padStart(12,'0')
 const frame={...body,token}
 stream.enqueue(encoder.encode(`id: ${token}\nevent: update\ndata: ${JSON.stringify(frame)}\n\n`))
}

function deliver(row:components['schemas']['BalloonDto'],delivered_at:string){
 row.delivered_at=delivered_at
 push({sections:[],balloon_deliveries:[{id:row.id,delivered_at}]})
}
export function remoteDeliver(){deliver(alpha,'2026-12-04T10:00:00.000900Z')}
export function mixedUpdate(){
 rows.splice(0,rows.length,makeRow('03','新增待发'),old,alpha,bravo)
 push({sections:['balloons'],balloon_deliveries:[{id:alpha.id,delivered_at:alpha.delivered_at!}]})
}
const operator=(r:Request)=>r.headers.get('authorization')==='Bearer test-jury'
export const balloonHandlers=[
 http.get('/api/judging/hosts',()=>HttpResponse.json([])),
 http.get('/api/judging/errors',()=>HttpResponse.json([])),
 http.get('/api/contests/:id/updates',({request})=>{
  if(!operator(request)||new URL(request.url).searchParams.get('view')!=='jury')return new HttpResponse(null,{status:403})
  return new HttpResponse(new ReadableStream<Uint8Array>({
   start(controller){stream=controller;stream.enqueue(encoder.encode(': ready\n\n'))},
  }),{headers:{'Content-Type':'text/event-stream'}})
 }),
 http.get('/api/contests/:id/balloons',async({request,params})=>{
  if(!operator(request)||params.id!==contest)return new HttpResponse(null,{status:403})
  balloonReads++
  const selected=structuredClone(rows)
  const pending=nextSnapshot
  nextSnapshot=undefined
  if(pending)await pending
  return HttpResponse.json(selected)
 }),
 http.post('/api/contests/:id/balloons/:balloon/deliver',({request,params})=>{
  if(!operator(request)||params.id!==contest)return new HttpResponse(null,{status:403})
  if(params.balloon!==bravo.id)return new HttpResponse(null,{status:404})
  directDeliveries++
  deliver(bravo,'2026-12-04T10:00:00.001000Z')
  return new HttpResponse(null,{status:204})
 }),
]

export function publishLateJudgment(){
 const early=makeRow('04','较早提交')
 alpha.first_to_solve=false
 early.first_to_solve=true
 rows.unshift(early)
 push({sections:[],balloon_upserts:[early],balloon_first_solves:[{problem_id:problem,team_id:early.team_id}]})
}
export function markOriginalWinner(){alpha.first_to_solve=true}
