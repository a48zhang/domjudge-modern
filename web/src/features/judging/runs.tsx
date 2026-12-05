import {useState} from 'react'
import {useQuery} from '@tanstack/react-query'
import {api,get,str} from '../../api/client'
import type {components} from '../../api/schema'
import {Button,Empty,ErrorInfo,Panel} from '../../components/ui/primitives'
import {VerdictBadge} from './verdict'

type Run=components['schemas']['SubmissionRun']
const diagnostics=[
 ['compare','对比输出','has_compare_log'],
 ['validator','校验器日志','has_validator_log'],
 ['interaction','交互记录','has_interaction_log'],
] as const
type Kind=components['schemas']['RunDiagnosticKind']
type Choice={runId:string;label:string;kind:Kind}
function label(r:Run,jury:boolean){
 return jury?r.testcase_id:`样例 ${r.ordinal}`
}
function ReadDiagnostics({submissionId,choice,onClose}:{submissionId:string;choice:Choice;onClose:()=>void}){
 const q=useQuery({queryKey:['judging','run-diagnostics',submissionId,choice.runId,choice.kind],queryFn:async({signal})=>{
  return get(await api.GET('/api/judging/submissions/{id}/runs/{run_id}/diagnostics/{kind}',{
   params:{path:{id:submissionId,run_id:choice.runId,kind:choice.kind}},signal,parseAs:'text',
  }))
 }})
 const kind=diagnostics.find(entry=>entry[0]===choice.kind)?.[1]
 return <Panel title={`${choice.label} · ${kind}`}>
  <div className="toolbar"><Button onClick={onClose}>关闭诊断</Button></div>
  <ErrorInfo error={q.error}/>
  {q.isPending&&<p role="status">读取诊断…</p>}
  {q.data!==undefined&&(q.data.length===0?<Empty label="该日志为空。"/>:<pre aria-label={kind}>{q.data}</pre>)}
 </Panel>
}
export function RunDetails({submissionId,runs,jury=false}:{submissionId:string;runs:Run[];jury?:boolean}){
 const [choice,setChoice]=useState<Choice>()
 const table=<div className="table-wrap"><table aria-label={jury?'测试点运行结果':'样例运行结果'}><thead><tr><th>测试点</th><th>判定</th><th>CPU ms</th><th>Wall ms</th>{jury&&<><th>内存 KiB</th><th>诊断</th></>}</tr></thead>
 <tbody>{runs.map(r=>{
  const display=label(r,jury)
  return <tr key={r.id}>
   <td>{display}{jury&&r.sample===true&&<span className="status ml-2">样例</span>}</td>
   <td><VerdictBadge verdict={r.verdict}/></td>
   <td>{str(r.cpu_time_ms)}</td><td>{str(r.wall_time_ms)}</td>{jury&&<td>{str(r.mem_kb)}</td>}
   {jury&&<td><div className="row-control">{diagnostics.map(([kind,caption,field])=>r[field]?<Button key={kind} aria-label={`${display} ${caption}`} onClick={()=>setChoice({runId:r.id,label:display,kind})}>{caption}</Button>:null)}</div></td>}
  </tr>
 })}</tbody></table></div>
 if(!jury){
  if(!runs.length)return null
  return <Panel title="样例测试点"><details><summary>展开样例运行详情</summary>{table}</details></Panel>
 }
 return <><Panel title="测试点运行结果">{runs.length?table:<Empty label="暂无运行记录。"/>}</Panel>
 {choice&&<ReadDiagnostics submissionId={submissionId} choice={choice} onClose={()=>setChoice(undefined)}/>}</>
}
