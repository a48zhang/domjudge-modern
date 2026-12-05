import { http, HttpResponse } from 'msw'
import { setupWorker } from 'msw/browser'
import type {components} from '../api/schema'

const contestId='019441d4-0000-7000-8000-000000000001'
const problemId='019441d4-0000-7000-8000-000000000002'
const languageId='019441d4-0000-7000-8000-000000000003'
const userId='019441d4-0000-7000-8000-000000000004'
const teamId='019441d4-0000-7000-8000-000000000006'
const diagnosticId='019441d4-0000-7000-8000-000000000070'
const sampleRunId='019441d4-0000-7000-8000-000000000071'
const secretRunId='019441d4-0000-7000-8000-000000000072'
const sampleRun:components['schemas']['SubmissionRun']={id:sampleRunId,testcase_id:'sample-1',ordinal:1,sample:true,verdict:'AC',cpu_time_ms:11,wall_time_ms:19,mem_kb:null,has_compare_log:false,has_validator_log:false,has_interaction_log:false}
const staffRuns=[
 {...sampleRun,mem_kb:3200,id:sampleRunId,testcase_id:'sample-1',sample:true},
 {id:secretRunId,testcase_id:'secret-07',ordinal:2,verdict:'WA',cpu_time_ms:21,wall_time_ms:48,mem_kb:6400,sample:false,has_compare_log:true,has_validator_log:true,has_interaction_log:true},
]
const mockLogs={compare:'compare output: expected <mark>42</mark>',validator:'validator result: wrong newline',interaction:'contestant > 14\nvalidator > 42'}
const subId='019441d4-0000-7000-8000-000000000005'
const contest:components['schemas']['ContestDto']={id:contestId,name:'测试赛',external_id:'practice',lifecycle:'started',allow_submit:true,submission_enabled:true,start_time:null,start_time_enabled:true,freeze_time:null,end_time:null,unfreeze_time:null,removed_intervals:[],penalty_time:20,scoring_mode:'icpc',public:true}
const board:components['schemas']['Board']={problems:[{id:problemId,label:'A'}],rows:[{rank:1,team_id:teamId,name:'演示队',hidden:false,unofficial:false,solved_count:1,points:1,penalty:10,cells:[{attempts:1,pending:0,solved:true,time:10,score:1,first_to_solve:true}]}]}
const state:{submissions:object[];sources:Map<string,ArrayBuffer>}={submissions:[],sources:new Map()}
const team=(r:Request)=>r.headers.get('authorization')==='Bearer test-team'
const jury=(r:Request)=>r.headers.get('authorization')==='Bearer test-jury'
const denied=()=>HttpResponse.json({message:'需要登录'},{status:401})
export const worker=setupWorker(
 http.get('/api/capabilities',()=>HttpResponse.json({printing:false,cds:false})),
 http.get('/api/identity/settings',()=>HttpResponse.json({self_registration:false,self_password_change:true,ip_binding:false})),
 http.get('/api/identity/me',({request})=>HttpResponse.json(jury(request)?{user_id:'019441d4-0000-7000-8000-000000000008',roles:['jury']}:team(request)?{user_id:userId,roles:['team']}:{user_id:null,roles:['public']})),
 http.post('/api/identity/login',async({request})=>{
  const credentials=await request.json() as {username:string;password:string}
  return credentials.username==='team'&&credentials.password==='demo'
   ?HttpResponse.json({access_token:'test-team',token_type:'Bearer',expires_in:28800})
   :HttpResponse.json({message:'用户名或密码错误'},{status:401})
 }),
 http.get('/api/contests',()=>HttpResponse.json([contest])),
 http.get('/api/contests/:id/problems',()=>HttpResponse.json([{id:problemId,problem_id:problemId,label:'A',name:'加法',short_name:'A',contest_id:contest.id,points:1,ordinal:0}])),
 http.get('/api/contests/:id/updates',()=>new HttpResponse(new ReadableStream({start(controller){controller.enqueue(new TextEncoder().encode(': fixture heartbeat\n\n'))}}),{headers:{'Content-Type':'text/event-stream'}})),
 http.get('/api/contests/:id/scoreboard/filters',()=>HttpResponse.json({categories:[],affiliations:[]})),
 http.get('/api/contests/:id/scoreboard',()=>HttpResponse.json(board)),
 http.get('/api/contests/:id/scoreboard/team/projection',({request})=>team(request)?HttpResponse.json({
  baseline:board,baseline_version:'"team-base"',overlay_version:'"team-overlay"',
  overlay:{remove:0,insert:0,own:board.rows[0],shift:null,clear_firsts:[]},
 }):denied()),
 http.get('/api/contests/:id/scoreboard/team',({request})=>team(request)?HttpResponse.json({...board,own_team_id:teamId}):denied()),
 http.get('/api/contests/:id/clarifications',()=>HttpResponse.json([])),
 http.get('/api/problems',()=>HttpResponse.json([{id:problemId,external_id:'addition',name:'加法',active_version_id:'v1',visibility:'public'}])),
 http.get('/api/problems/languages',()=>HttpResponse.json([{id:languageId,name:'C++',extensions:['cpp'],allow_submit:true}])),
 http.get('/api/judging/submissions',({request})=>team(request)?HttpResponse.json(state.submissions):denied()),
 http.post('/api/judging/source',async({request})=>{
  if(!team(request))return denied()
  const body=await request.arrayBuffer()
  const digest=Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',body))).map(n=>n.toString(16).padStart(2,'0')).join('')
  state.sources.set(digest,body)
  return HttpResponse.json({sha256:digest,size_bytes:body.byteLength})
 }),
 http.post('/api/judging/submissions',async({request})=>{
  if(!team(request))return denied()
  const body=await request.json() as {files:{name:string;sha256:string}[]}
  if(!body.files.every(f=>state.sources.has(f.sha256)))return HttpResponse.json({message:'源码尚未上传'},{status:400})
  const submission={...body,files_manifest:body.files,id:subId,created_at:'2026-12-04T00:00:00Z',valid:true,verdict:'pending',problem_name:'加法',language_name:'C++',sample_details_enabled:false,runs:[]}
  state.submissions.push(submission)
  return HttpResponse.json(submission,{status:201})
 }),
 http.get('/api/judging/submissions/'+diagnosticId,({request})=>{
  if(!team(request)&&!jury(request))return denied()
  return HttpResponse.json({id:diagnosticId,status:'done',verdict:'WA',valid:true,files_manifest:[],sample_details_enabled:true,runs:jury(request)?staffRuns:[sampleRun]})
 }),
 http.get('/api/judging/submissions/'+diagnosticId+'/runs/'+secretRunId+'/diagnostics/:kind',({request,params})=>{
  if(!jury(request))return denied()
  const text=mockLogs[String(params.kind) as keyof typeof mockLogs]
  return text===undefined?new HttpResponse(null,{status:404}):new HttpResponse(text,{headers:{'Content-Type':'text/plain'}})
 }),
 http.get('/api/judging/submissions/:id',({request})=>team(request)?HttpResponse.json(state.submissions[0]):denied()),
 http.get('/api/judging/submissions/:id/source/:sha256',({request,params})=>team(request)?new HttpResponse(state.sources.get(String(params.sha256)),{headers:{'Content-Type':'text/plain'}}):denied()),
)
