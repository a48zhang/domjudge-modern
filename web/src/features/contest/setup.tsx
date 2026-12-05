import {useState} from 'react'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {api,get,raw} from '../../api/client'
import type {components} from '../../api/schema'
import {Button,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {contestCatalogKey,useContest,useContests,type Contest} from './context'
import {ContestClock} from './scoreboard'
import {ContestArchive} from './interop'
import {ContestYaml} from './contest-yaml'
import {ProblemAssignment} from './problem-assignment'

type Action=components['schemas']['Action']

const isoLocal=(s:string)=>s ? new Date(s).toISOString() : null
const localTime=(s:string|null|undefined)=>{
 if(!s)return ''
 const d=new Date(s)
 return new Date(d.getTime()-d.getTimezoneOffset()*60000).toISOString().slice(0,16)
}
type Interval={start:string;end:string}
function ContestConfig({contest,onSaved}:{contest?:Contest;onSaved:()=>Promise<unknown>}){
 const [name,setName]=useState(contest?.name??''),[external,setExternal]=useState(contest?.external_id??'')
 const [timings,setTimings]=useState({start_time:localTime(contest?.start_time),freeze_time:localTime(contest?.freeze_time),end_time:localTime(contest?.end_time),unfreeze_time:localTime(contest?.unfreeze_time)})
 const [intervals,setIntervals]=useState<Interval[]>(()=>((contest?.removed_intervals??[]) as Interval[]).map(i=>({start:localTime(i.start),end:localTime(i.end)})))
 const [visible,setVisible]=useState(contest?.public??false),[enabled,setEnabled]=useState(contest?.start_time_enabled??false)
 const [submissionEnabled,setSubmissionEnabled]=useState(contest?.submission_enabled??true)
 const [mode,setMode]=useState(contest?.scoring_mode??'icpc'),[penalty,setPenalty]=useState(contest?.penalty_time??20)
 const m=useMutation({mutationFn:()=>raw('/api/contests'+(contest?'/'+contest.id:''),{method:contest?'PUT':'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({
  name,external_id:external,public:visible,start_time_enabled:enabled,submission_enabled:submissionEnabled,scoring_mode:mode,penalty_time:penalty,
  ...Object.fromEntries(Object.entries(timings).map(([k,v])=>[k,isoLocal(v)])),
  removed_intervals:intervals.map(i=>({start:isoLocal(i.start),end:isoLocal(i.end)}))
 })}),onSuccess:()=>onSaved()})
 return <Panel title={contest?'编辑 '+contest.name:'新建比赛'}><ErrorInfo error={m.error}/><form className="stack" onSubmit={e=>{e.preventDefault();m.mutate()}}>
 <div className="form-row"><label>赛事名称<Input value={name} onChange={e=>setName(e.target.value)} required/></label><label>赛事外部 ID<Input value={external} onChange={e=>setExternal(e.target.value)} required/></label>
 <label>计分模式<select value={mode} onChange={e=>setMode(e.target.value)}><option value="icpc">ICPC</option><option value="ioi">IOI</option></select></label><label>罚时（分钟）<Input type="number" min={0} value={penalty} onChange={e=>setPenalty(Number(e.target.value))}/></label></div>
 <div className="form-row">{Object.entries({start_time:'开赛',freeze_time:'封榜',end_time:'结束',unfreeze_time:'解榜'}).map(([key,label])=><label key={key}>{label}<Input type="datetime-local" value={timings[key as keyof typeof timings]} onChange={e=>setTimings({...timings,[key]:e.target.value})}/></label>)}</div>
 <div className="stack">{intervals.map((p,i)=><div className="form-row" key={i}><label>剔除时段起点<Input type="datetime-local" required value={p.start} onChange={e=>setIntervals(values=>values.map((v,j)=>j===i?{...v,start:e.target.value}:v))}/></label><label>剔除时段终点<Input type="datetime-local" required value={p.end} onChange={e=>setIntervals(values=>values.map((v,j)=>j===i?{...v,end:e.target.value}:v))}/></label><Button type="button" onClick={()=>setIntervals(values=>values.filter((_,j)=>i!==j))}>删除时段</Button></div>)}</div>
 <div className="form-row"><Button type="button" onClick={()=>setIntervals([...intervals,{start:'',end:''}])}>添加剔除时段</Button>
 <label className="flex items-center"><input type="checkbox" checked={visible} onChange={e=>setVisible(e.target.checked)}/>公开赛事</label>
 <label className="flex items-center"><input type="checkbox" checked={enabled} onChange={e=>setEnabled(e.target.checked)}/>启用开赛时间</label>
 <label className="flex items-center"><input type="checkbox" checked={submissionEnabled} onChange={e=>setSubmissionEnabled(e.target.checked)}/>允许提交</label><Button className="primary" disabled={m.isPending}>保存</Button>{m.isSuccess&&<p role="status">已保存赛事配置。</p>}</div>
 </form></Panel>
}
const lifecycleActions:Record<string,Action[]>={
 draft:['activate'],inactive:['activate','finalize'],active:['start','deactivate'],
 started:['freeze','end'],frozen:['end'],ended:['unfreeze','deactivate'],
 unfrozen:['deactivate','finalize'],
}
const actionLabels:Record<Action,string>={
 activate:'激活赛事',start:'开始比赛',freeze:'封榜',end:'结束比赛',
 unfreeze:'解榜',deactivate:'停用赛事',finalize:'完成赛事',
}
export function LifecycleActions({contest}:{contest:Contest}){
 const client=useQueryClient()
 const m=useMutation({
  mutationFn:async(action:Action)=>get(await api.POST('/api/contests/{id}/lifecycle',{params:{path:{id:contest.id}},body:{action}})),
  onSuccess:()=>client.invalidateQueries({queryKey:contestCatalogKey}),
 })
 const actions=lifecycleActions[contest.lifecycle]??[]
 if(!actions.length&&!m.error)return null
 return <><div className="toolbar" role="group" aria-label="赛程快捷操作">{actions.map(action=>
  <Button key={action} type="button" disabled={m.isPending} onClick={()=>m.mutate(action)}>{actionLabels[action]}</Button>)}</div>
  <ErrorInfo error={m.error}/>
 </>
}

export function Contests(){
 const q=useContests(),c=useQueryClient()
 const m=useMutation({mutationFn:async({id,action}:{id:string;action:Action})=>get(await api.POST('/api/contests/{id}/lifecycle',{params:{path:{id}},body:{action}})),onSuccess:()=>c.invalidateQueries({queryKey:['contests']})})
 const [action,setAction]=useState<Action>('start'),[editing,setEditing]=useState('')
 const selected=q.data?.find(x=>x.id===editing),current=useContest(),assignmentContest=selected??current
 return <><h1>赛程管理</h1><ErrorInfo error={q.error||m.error}/><div className="toolbar"><select value={action} onChange={e=>setAction(e.target.value as Action)} aria-label="赛程操作">{['activate','start','freeze','end','unfreeze','deactivate','finalize'].map(x=><option key={x}>{x}</option>)}</select></div>
 {q.data?.map(x=><Panel title={x.name} key={x.id}><div className="toolbar"><span>{x.lifecycle}</span><ContestClock contest={x}/><Button disabled={m.isPending} onClick={()=>m.mutate({id:x.id,action})}>执行 {action}</Button><Button onClick={()=>setEditing(x.id)}>编辑</Button></div></Panel>)}
 {selected&&<Button onClick={()=>setEditing('')}>新建另一场比赛</Button>}
 {assignmentContest&&<ProblemAssignment key={assignmentContest.id} id={assignmentContest.id} name={assignmentContest.name}/>}
 <ContestYaml contest={assignmentContest}/>
 <ContestArchive id={assignmentContest?.id}/>
 <ContestConfig key={selected?.id??'new'} contest={selected} onSaved={()=>c.invalidateQueries({queryKey:['contests']})}/>
 </>
}


export function ConfigChecker(){
 const id=useContest()?.id
 const q=useQuery({queryKey:['contests',id,'config-check'],enabled:!!id,queryFn:async()=>get(await api.GET('/api/contests/{id}/config-check',{params:{path:{id:id!}}}))})
 return <><h1>配置自检</h1>{!id?<p>请选择比赛。</p>:<>
 <div className="toolbar"><Button disabled={q.isFetching} onClick={()=>q.refetch()}>重新检查</Button>{q.data&&<span className={`status ${q.data.ready?'accepted':'wrong'}`}>{q.data.ready?'检查通过':'有未通过项'}</span>}</div>
 <ErrorInfo error={q.error}/>{q.data&&<table><thead><tr><th>检查项</th><th>状态</th><th>说明</th></tr></thead><tbody>{q.data.checks.map(x=><tr key={x.code}><td>{x.code}</td><td>{x.ok?'通过':'未通过'}</td><td>{x.detail}</td></tr>)}</tbody></table>}</>}</>
}
