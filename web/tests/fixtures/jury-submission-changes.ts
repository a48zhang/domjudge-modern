import {http,HttpResponse} from 'msw'
import type {components} from '../../src/api/schema'

const contest='019441d4-0000-7000-8000-000000000001'
const language='019441d4-0000-7000-8000-000000000003'
const problem='019441d4-0000-7000-8000-000000000002'
const team='019441d4-0000-7000-8000-000000000006'
export const submissionId=(rank:number)=>`019441d4-0000-7000-8100-${String(rank).padStart(12,'0')}`
const rows:components['schemas']['Page']['items']=Array.from({length:130},(_,index)=>({
 id:submissionId(index+1),contest_id:contest,scope_type:'contest',problem_id:problem,problem_version_id:problem,
 team_id:team,user_id:team,language_id:language,valid:true,files_manifest:[],
 created_at:new Date(Date.UTC(2026,11,3,10,0,0)-index*1000).toISOString(),status:'pending',
}))
const streams=new Set<ReadableStreamDefaultController<Uint8Array>>()
export const reads:{cursor:string|null;status:string|null}[]=[]
const encoder=new TextEncoder()

export function finish(rank:number){
 const row=rows[rank-1]
 const change={id:row.id,active_judging_id:submissionId(200+rank),valid:true,verdict:'AC',status:'done',score:null}
 Object.assign(row,change)
 const frame:components['schemas']['UpdateFrame']={
  sections:[],token:submissionId(300+rank),submission_changes:[change],
 }
 for(const stream of streams)stream.enqueue(encoder.encode(`event: update\ndata: ${JSON.stringify(frame)}\n\n`))
}

export const handlers=[
 http.get('/api/judging/hosts',()=>HttpResponse.json([])),
 http.get('/api/judging/errors',()=>HttpResponse.json([])),
 http.get('/api/contests/:id/teams',()=>HttpResponse.json([{id:team,name:'Fixture team'}])),
 http.get('/api/contests/:id/updates',({request})=>{
  if(new URL(request.url).searchParams.get('view')!=='jury'||request.headers.get('authorization')!=='Bearer test-jury')return new HttpResponse(null,{status:403})
  let controller:ReadableStreamDefaultController<Uint8Array>
  return new HttpResponse(new ReadableStream<Uint8Array>({
   start(stream){controller=stream;streams.add(stream);stream.enqueue(encoder.encode(': fixture heartbeat\n\n'))},
   cancel(){streams.delete(controller)},
  }),{headers:{'Content-Type':'text/event-stream'}})
 }),
 http.get('/api/judging/submissions/page',({request})=>{
  if(request.headers.get('authorization')!=='Bearer test-jury')return new HttpResponse(null,{status:403})
  const query=new URL(request.url).searchParams,cursor=query.get('cursor'),status=query.get('status')
  reads.push({cursor,status})
  const selected=status?rows.filter(row=>row.status===status):rows
  const start=cursor?selected.findIndex(row=>row.id===cursor)+1:0
  const items=selected.slice(start,start+50)
  return HttpResponse.json({items,next_cursor:start+50<selected.length?items.at(-1)?.id:null})
 }),
]
