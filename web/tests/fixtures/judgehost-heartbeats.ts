import {http,HttpResponse} from 'msw'

const knownId='019441d4-0000-7000-8000-000000000080'
export const initialHeartbeat='2026-12-04T10:00:00Z'
export const nextHeartbeat='2026-12-04T10:00:15Z'
const host={id:knownId,hostname:'runner-fixture',parallel_slots:2,active_slots:0,enabled:true,last_heartbeat:initialHeartbeat}
export let hostReads=0
let stream:ReadableStreamDefaultController<Uint8Array>
const encoder=new TextEncoder()
const otherHosts=[
 {id:'019441d4-0000-7000-8000-000000000082',hostname:'never-connected',parallel_slots:4,enabled:true,last_heartbeat:null},
 {id:'019441d4-0000-7000-8000-000000000083',hostname:'disabled-fixture',parallel_slots:1,enabled:false,last_heartbeat:initialHeartbeat},
]

export function emitHeartbeat(){
 host.last_heartbeat=nextHeartbeat
 const frame={
  token:'019441d4-0000-7000-8000-000000000081',sections:[],
  heartbeats:[{id:knownId,last_heartbeat:nextHeartbeat},{id:'019441d4-0000-7000-8000-000000000099',last_heartbeat:nextHeartbeat}],
 }
 stream.enqueue(encoder.encode(`id: ${frame.token}\nevent: update\ndata: ${JSON.stringify(frame)}\n\n`))
}

export function emitManagement(){
 host.parallel_slots=3
 stream.enqueue(encoder.encode('event: update\ndata: {"sections":["judgehosts"]}\n\n'))
}

export const hostHandlers=[
 http.get('/api/judging/errors',()=>HttpResponse.json([])),
 http.get('/api/judging/hosts',({request})=>{
  if(request.headers.get('authorization')!=='Bearer test-jury')return new HttpResponse(null,{status:403})
  hostReads++
  return HttpResponse.json([host,...otherHosts])
 }),
 http.get('/api/contests/:id/updates',({request})=>{
  if(new URL(request.url).searchParams.get('view')!=='jury'||request.headers.get('authorization')!=='Bearer test-jury')return new HttpResponse(null,{status:403})
  return new HttpResponse(new ReadableStream<Uint8Array>({
   start(controller){stream=controller;controller.enqueue(encoder.encode(': ready\n\n'))},
  }),{headers:{'Content-Type':'text/event-stream'}})
 }),
]
