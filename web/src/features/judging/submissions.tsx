import {lazy,Suspense,useRef,useState} from 'react'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {v7 as uuidv7} from 'uuid'
import type {components} from '../../api/schema'
import {api,get,raw,str,endpoint,token} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {useContest} from '../contest'
import {useContestProblems} from '../contest/problem-catalog'
import {useLanguages} from '../problems'
import {useMe} from '../identity'
import {VerdictBadge} from './verdict'
import {RunDetails} from './runs'

const SourceCode=lazy(()=>import('../../components/SourceCode'))
export function SubmitForm(){
 const contest=useContest()
 return contest?<ContestSubmissionForm key={contest.id} id={contest.id} open={contest.allow_submit===true}/>:<Empty label="请选择比赛。"/>
}
function ContestSubmissionForm({id,open}:{id:string;open:boolean}){
 const catalog=useContestProblems(id,false,open),langs=useLanguages(),client=useQueryClient()
 const submission=useRef<{fingerprint:string;id:string}|undefined>(undefined)
 const upload=useRef<{files:File[];manifest:{name:string;sha256:string}[]}|undefined>(undefined)
 const fileInput=useRef<HTMLInputElement>(null)
 const [problem,setProblem]=useState(''),[language,setLanguage]=useState(''),[entry,setEntry]=useState(''),[files,setFiles]=useState<File[]>([])
 const choose=(selected:File[])=>{
  setFiles(selected)
  const ext=selected[0]?.name.split('.').at(-1)?.toLowerCase()
  const found=langs.data?.find(x=>Array.isArray(x.extensions)&&x.extensions.some(e=>String(e).replace(/^\./,'').toLowerCase()===ext))
  if(found&&typeof found.id==='string')setLanguage(found.id)
 }
 const m=useMutation({mutationFn:async()=>{
  if(upload.current?.files!==files){
   const manifest=await Promise.all(files.map(async f=>{const out=await raw<{sha256:string}>('/api/judging/source',{method:'POST',body:f,headers:{'Content-Type':'application/octet-stream'}});return {name:f.name,sha256:out.sha256}}))
   upload.current={files,manifest}
  }
  const uploaded=upload.current.manifest
  const fingerprint=JSON.stringify([id,problem,language,entry,uploaded])
  if(submission.current?.fingerprint!==fingerprint)submission.current={fingerprint,id:uuidv7()}
  const response=await api.POST('/api/judging/submissions',{body:{id:submission.current.id,contest_id:id,problem_id:problem,language_id:language,entry_point:entry||undefined,files:uploaded}})
  if(response.error?.error==='entry_point_required')
   throw new Error('这道题需要填写入口点。')
  if(response.error?.error==='submissions_paused')
   throw new Error('裁判已暂停接收提交，恢复后可重试。')
  return get(response)
 },onSuccess:async()=>{submission.current=undefined;upload.current=undefined;setFiles([]);if(fileInput.current)fileInput.current.value='';await client.invalidateQueries({queryKey:['judging','submissions']})}})
 return <Panel title="提交代码"><ErrorInfo error={(open?catalog.error:null)||langs.error||m.error}/><form className="stack" onSubmit={e=>{e.preventDefault();if(open)m.mutate()}}>
 {!open&&<p role="status">当前未开放提交。</p>}
 <fieldset className="stack" disabled={!open}>
 <div className="form-row"><label>题目<select aria-label="提交题目" required value={problem} onChange={e=>setProblem(e.target.value)}><option value="">选择题目</option>{catalog.data?.map(x=><option value={x.id} key={x.id}>{x.label} · {x.name}</option>)}</select></label>
 <label>语言<select required value={language} onChange={e=>setLanguage(e.target.value)}><option value="">选择语言</option>{langs.data?.filter(x=>x.allow_submit!==false).map(x=><option value={str(x.id)} key={str(x.id)}>{str(x.name)}</option>)}</select></label>
 <label>入口点<Input value={entry} onChange={e=>setEntry(e.target.value)}/></label></div>
 <label className="drop" onDragOver={e=>e.preventDefault()} onDrop={e=>{e.preventDefault();if(open)choose(Array.from(e.dataTransfer.files))}}>
  源码文件，可多选或拖放<input className="input" ref={fileInput} type="file" multiple onChange={e=>choose(Array.from(e.target.files??[]))}/>
  {files.length>0&&<span>{files.map(f=>f.name).join('、')}</span>}
 </label>
 <Button className="primary" disabled={m.isPending||files.length===0}>提交</Button></fieldset>
 {m.isSuccess&&<p role="status">提交已受理。</p>}</form></Panel>
}
export function SourceViewer({id,files}:{id:string;files:components['schemas']['Source'][]}){
 const [digest,setDigest]=useState('')
 const q=useQuery({queryKey:['judging','source',id,digest],enabled:!!digest,queryFn:async()=>{
  const headers=new Headers(),credential=token.get();if(credential)headers.set('Authorization',`Bearer ${credential}`)
  const r=await fetch(`${endpoint}/api/judging/submissions/${encodeURIComponent(id)}/source/${encodeURIComponent(digest)}`,{headers})
  if(!r.ok)throw Error(`源码读取失败（${r.status}）`)
  return r.text()
 }})
 return <Panel title="源码"><div className="toolbar">{files.map(f=><Button key={f.name} onClick={()=>setDigest(f.sha256)}>{f.name}</Button>)}</div><ErrorInfo error={q.error}/>{q.data!==undefined&&<Suspense fallback={<p>加载源码…</p>}><SourceCode content={q.data} name={str(files.find(f=>f.sha256===digest)?.name)}/></Suspense>}</Panel>
}
export function SubmissionDetail({id,jury=false,judgingId}:{id:string;jury?:boolean;judgingId?:string}){
 const c=useQueryClient(),p={params:{path:{id}}}
 const admin=useMe().data?.roles.includes('admin')??false
 const q=useQuery({queryKey:['judging','submission',id,judgingId],queryFn:async()=>get(await api.GET('/api/judging/submissions/{id}',{params:{path:{id},query:{judging_id:judgingId}}}))})
 const [verdict,setVerdict]=useState<components['schemas']['Verdict']>('AC')
 const manual=useMutation({mutationFn:async()=>get(await api.PATCH('/api/judging/submissions/{id}/verdict',{...p,body:{verdict}})),onSuccess:()=>c.invalidateQueries({queryKey:['judging']})})
 const m=useMutation({mutationFn:async(action:'full'|'valid')=>get(await (action==='full'?api.POST('/api/judging/submissions/{id}/full',p):api.PATCH('/api/judging/submissions/{id}/validity',{...p,body:{valid:q.data?.valid!==true}}))),onSuccess:()=>c.invalidateQueries({queryKey:['judging']})})
 const row=q.data
 return <><h1>提交详情</h1><ErrorInfo error={q.error||m.error||manual.error}/>{row&&<>
 <Panel title={id}><div className="toolbar"><VerdictBadge late={!jury&&row.late} verdict={!jury&&row.late?row.verdict:row.verdict??row.status}/>{judgingId&&<span className="status">{row.active_judging_id===judgingId?'当前判定':'重判或历史结果'}</span>}
 {jury&&!judgingId&&<><Button disabled={m.isPending} onClick={()=>m.mutate('full')}>完整评测</Button><Button disabled={m.isPending} onClick={()=>m.mutate('valid')}>{row.valid?'忽略提交':'设为有效'}</Button><select aria-label="人工判定" value={verdict} onChange={e=>setVerdict(e.target.value as components['schemas']['Verdict'])}>{['AC','WA','TLE','MLE','OLE','RTE','CE','JE'].map(v=><option key={v}>{v}</option>)}</select><Button disabled={manual.isPending||row.status!=='done'} onClick={()=>manual.mutate()}>修正判定</Button></>}</div>
 {jury&&admin&&row.judging_id&&row.judging_id===row.active_judging_id&&(row.status==='pending'||row.status==='running')&&
  <QueuePriorityControls key={row.judging_id} judgingId={row.judging_id}/>}
 {row.compile_output&&<pre>{row.compile_output}</pre>}</Panel>
 <SourceViewer id={id} files={row.files_manifest}/>
 {(jury||row.sample_details_enabled)&&<RunDetails key={`${id}:${judgingId??''}`} submissionId={id} runs={row.runs} jury={jury}/>}</>}</>
}

type JobPriority=components['schemas']['JobPriority']
const priorityLabels={high:'高',default:'默认',low:'低'} satisfies Record<JobPriority,string>

function QueuePriorityControls({judgingId}:{judgingId:string}){
 const [priority,setPriority]=useState<JobPriority|''>('')
 const m=useMutation({
  mutationFn:async(priority:JobPriority)=>{
   const r=await api.PATCH('/api/judging/jobs/{id}/priority',{params:{path:{id:judgingId}},body:{priority}})
   if(r.response.status===404)return 'unavailable' as const
   get(r)
   return 'updated' as const
  },
  onSuccess:()=>setPriority(''),
 })
 if(m.data==='unavailable')return <p role="status">该判定已无待调度任务。</p>
 return <form className="toolbar" onSubmit={e=>{e.preventDefault();if(priority)m.mutate(priority)}}>
  <label>设置队列优先级<select value={priority} required disabled={m.isPending} onChange={e=>{m.reset();setPriority(e.target.value as JobPriority|'')}}>
   <option value="">选择优先级</option>{(Object.keys(priorityLabels) as JobPriority[]).map(key=><option key={key} value={key}>{priorityLabels[key]}</option>)}
  </select></label>
  <Button disabled={!priority||m.isPending}>应用优先级</Button>
  {m.data==='updated'&&m.variables&&<span role="status">队列优先级已设为「{priorityLabels[m.variables]}」。</span>}
  <ErrorInfo error={m.error}/>
 </form>
}
