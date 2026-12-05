import {http,HttpResponse} from 'msw'
import type {components} from '../../src/api/schema'

export const BOARD_SIZE=1_250
export const SUBMISSIONS_SIZE=10_000
const contest='019441d4-0000-7000-8000-000000000001'
const problem='019441d4-0000-7000-8000-000000000002'
const language='019441d4-0000-7000-8000-000000000003'
const team='019441d4-0000-7000-8000-000000000006'
export const submissionId=(index:number)=>`019441d4-0000-7000-8000-${index.toString().padStart(12,'0')}`
const board:components['schemas']['Board']={
 problems:[{id:problem,label:'A'}],
 rows:Array.from({length:BOARD_SIZE},(_,index)=>({
  rank:index+1,team_id:submissionId(index+1),name:`规模队伍 ${index+1}`,hidden:false,unofficial:false,
  solved_count:1,points:1,penalty:index+1,cells:[{attempts:1,pending:0,solved:true,time:index+1,score:1,first_to_solve:index===0}],
 })),
}

const enc=new TextEncoder()
const streams=new Set<ReadableStreamDefaultController<Uint8Array>>()
export const submissionRequests:{cursor:string|null;verdict:string|null}[]=[]
let revisedHead=false
export function changeLatestVerdict(){
 revisedHead=true
 for(const stream of streams)stream.enqueue(enc.encode('event: update\ndata: {"sections":["submissions"]}\n\n'))
}
export const scaleHandlers=[
 http.get('/api/judging/hosts',()=>HttpResponse.json([])),
 http.get('/api/judging/errors',()=>HttpResponse.json([])),
 http.get('/api/contests/:id/updates',({request})=>{
  if(new URL(request.url).searchParams.get('view')==='jury'&&request.headers.get('authorization')!=='Bearer test-jury')return new HttpResponse(null,{status:403})
  let controller:ReadableStreamDefaultController<Uint8Array>
  return new HttpResponse(new ReadableStream<Uint8Array>({
   start(stream){controller=stream;streams.add(stream);stream.enqueue(enc.encode(': fixture heartbeat\n\n'))},
   cancel(){streams.delete(controller)},
  }),{headers:{'Content-Type':'text/event-stream'}})
 }),
 http.get('/api/contests/:id/scoreboard',()=>HttpResponse.json(board)),
 http.get('/api/contests/:id/teams',()=>HttpResponse.json([{id:team,name:'规模队伍',external_id:'scale-team',contest_id:contest}])),
 http.get('/api/judging/submissions/page',({request})=>{
  if(request.headers.get('authorization')!=='Bearer test-jury')return new HttpResponse(null,{status:403})
  const query=new URL(request.url).searchParams
  const limit=Number(query.get('limit'))
  const cursor=query.get('cursor')
  const verdict=query.get('verdict')
  submissionRequests.push({cursor,verdict})
  const start=cursor?Number(atob(cursor)):0
  if(query.get('contest_id')!==contest||limit!==50||!Number.isInteger(start)||start<0||start>SUBMISSIONS_SIZE)
   return HttpResponse.json({message:'Invalid fixture cursor query'},{status:400})
  const count=verdict==='WA'?(revisedHead?1:0):SUBMISSIONS_SIZE
  const end=Math.min(start+limit,count)
  const result:components['schemas']['Page']={
   items:Array.from({length:end-start},(_,index)=>({
    id:submissionId(start+index+1),contest_id:contest,problem_id:problem,problem_version_id:problem,
    scope_type:'contest',user_id:team,team_id:team,language_id:language,
    created_at:'2026-12-03T10:00:00Z',valid:true,files_manifest:[],status:'done',verdict:revisedHead&&start+index===0?'WA':'AC',
   })),
   next_cursor:end<count?btoa(String(end)):null,
  }
  return HttpResponse.json(result)
 }),
]
