import {useState} from 'react'
import {Link} from '@tanstack/react-router'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {api,get,str} from '../../api/client'
import type {components} from '../../api/schema'
import {Button as MatrixButton} from '../../components/ui/button'
import {Button,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {useContest} from '../contest'
import {useLanguages} from '../problems'
import {records,useHosts} from './queries'
import {VerdictBadge} from './verdict'

type Filter=components['schemas']['Filter']
type Verdict=components['schemas']['Verdict']
const verdicts:Verdict[]=['AC','WA','TLE','MLE','OLE','RTE','CE','JE']
const progress=(done:unknown,total:unknown)=>typeof done==='number'&&typeof total==='number'?`已完成 ${done} / ${total}`:'—'

export function Rejudgings(){
 const id=useContest()?.id
 const q=useQuery({queryKey:['judging','rejudgings'],queryFn:async()=>get(await api.GET('/api/judging/rejudgings'))})
 return <><h1>重判</h1><ErrorInfo error={q.error}/>
 <RejudgingCreate key={id} id={id}/>
 <table><thead><tr><th>原因</th><th>状态</th><th>进度</th></tr></thead><tbody>{q.data?.map(x=><tr key={str(x.id)}><td><Link to="/jury/rejudgings/$id" params={{id:str(x.id)}}>{str(x.reason)}</Link></td><td>{str(x.status)}</td><td>{progress(x.finished_count,x.judging_count)}</td></tr>)}</tbody></table></>
}

function RejudgingCreate({id}:{id?:string}){
 const c=useQueryClient()
 const teams=useQuery({queryKey:['contests',id,'teams'],enabled:!!id,
  queryFn:async()=>get(await api.GET('/api/contests/{id}/teams',{params:{path:{id:id!}}}))})
 const languages=useLanguages(),hosts=useHosts()
 const [reason,setReason]=useState(''),[filter,setFilter]=useState<Omit<Filter,'contest_id'>>({})
 const [auto,setAuto]=useState(false),[repeat,setRepeat]=useState(1)
 const set=<K extends keyof typeof filter>(key:K,value:(typeof filter)[K])=>setFilter(current=>({...current,[key]:value}))
 const m=useMutation({mutationFn:async()=>get(await api.POST('/api/judging/rejudgings',{body:{reason,filter:{contest_id:id,...filter},auto_apply:auto,repeat_count:repeat}})),onSuccess:()=>c.invalidateQueries({queryKey:['judging','rejudgings']})})
 return <><ErrorInfo error={m.error||teams.error||languages.error||hosts.error}/><Panel title="创建重判"><form className="form-row" onSubmit={e=>{e.preventDefault();m.mutate()}}>
 <Input value={reason} onChange={e=>setReason(e.target.value)} placeholder="重判原因" aria-label="重判原因" required/>
 <Input value={filter.problem_id??''} onChange={e=>set('problem_id',e.target.value||undefined)} placeholder="题目 ID（可选）" aria-label="题目 ID"/>
 <label>队伍<select value={filter.team_id??''} onChange={e=>set('team_id',e.target.value||undefined)}><option value="">全部队伍</option>{teams.data?.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select></label>
 <label>语言<select value={filter.language_id??''} onChange={e=>set('language_id',e.target.value||undefined)}><option value="">全部语言</option>{languages.data?.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select></label>
 <label>原判定<select value={filter.verdict??''} onChange={e=>set('verdict',verdicts.find(x=>x===e.target.value))}><option value="">全部判定</option>{verdicts.map(x=><option key={x}>{x}</option>)}</select></label>
 <label>判题节点<select value={filter.judgehost_id??''} onChange={e=>set('judgehost_id',e.target.value||undefined)}><option value="">全部节点</option>{hosts.data?.map(x=><option key={str(x.id)} value={str(x.id)}>{str(x.hostname)}</option>)}</select></label>
 <Input type="number" min={1} value={repeat} onChange={e=>setRepeat(Number(e.target.value))} aria-label="重复次数"/>
 <label className="flex items-center"><input type="checkbox" checked={auto} onChange={e=>setAuto(e.target.checked)}/>自动应用</label><Button disabled={!id||m.isPending}>创建</Button>
 </form></Panel></>
}
export function RejudgingDetail({id}:{id:string}){
 const c=useQueryClient(),params={path:{id}}
 const q=useQuery({queryKey:['judging','rejudgings',id],queryFn:async()=>get(await api.GET('/api/judging/rejudgings/{id}',{params}))})
 const m=useMutation({mutationFn:async(action:'apply'|'cancel')=>get(await(action==='apply'?api.POST('/api/judging/rejudgings/{id}/apply',{params}):api.POST('/api/judging/rejudgings/{id}/cancel',{params}))),onSuccess:()=>c.invalidateQueries({queryKey:['judging']})})
 const d=q.data??{},items=records(d.items)
 return <><h1>重判详情</h1><ErrorInfo error={q.error||m.error}/>{q.data&&<Panel title={str(d.reason)}><div className="toolbar">{str(d.status)} <span>{progress(items.filter(x=>x.status==='done').length,items.length)}</span> <Button disabled={m.isPending} onClick={()=>m.mutate('apply')}>应用</Button><Button disabled={m.isPending} onClick={()=>m.mutate('cancel')}>取消</Button></div>
 <RejudgingMatrix key={id} rows={items}/></Panel>}</>
}

const pending='未完成', noBaseline='无原判定'
const verdictOrder=['AC','WA','TLE','MLE','RTE','OLE','CE','JE',noBaseline,pending]
const orderVerdicts=(verdicts:Iterable<string>)=>[...new Set(verdicts)].sort((left,right)=>
 (verdictOrder.indexOf(left)+1||verdictOrder.length+1)-(verdictOrder.indexOf(right)+1||verdictOrder.length+1)||left.localeCompare(right))
const before=(row:Record<string,unknown>)=>typeof row.old_verdict==='string'?row.old_verdict:noBaseline
const after=(row:Record<string,unknown>)=>typeof row.new_verdict==='string'?row.new_verdict:pending
const pairName=(oldVerdict:string,newVerdict:string)=>`${oldVerdict} → ${newVerdict}`

function RejudgingMatrix({rows}:{rows:Record<string,unknown>[]}){
 const [selected,setSelected]=useState<{oldVerdict:string;newVerdict:string}|null>(null)
 const cells=new Map<string,Map<string,typeof rows>>()
 for(const row of rows){
  const old=before(row),next=after(row)
  let column=cells.get(old)
  if(!column)cells.set(old,column=new Map())
  let matches=column.get(next)
  if(!matches)column.set(next,matches=[])
  matches.push(row)
 }
 const oldVerdicts=orderVerdicts(cells.keys()),newVerdicts=orderVerdicts(rows.map(after))
 const active=selected?cells.get(selected.oldVerdict)?.get(selected.newVerdict):undefined
 const shown=active??rows
 if(!rows.length)return <p className="muted">暂无候选判定。</p>
 return <>
  <p className="muted">行：旧判定；列：新判定。高亮表示判定发生变化，未完成的候选不计为变化。</p>
  <div className="overflow-x-auto">
   <table aria-label="重判判定差异矩阵">
    <thead><tr><th scope="col">旧判定 / 新判定</th>{newVerdicts.map(verdict=><th key={verdict} scope="col">{verdict}</th>)}</tr></thead>
    <tbody>{oldVerdicts.map(oldVerdict=><tr key={oldVerdict}><th scope="row">{oldVerdict}</th>{newVerdicts.map(newVerdict=>{
     const count=cells.get(oldVerdict)?.get(newVerdict)?.length??0
     const label=pairName(oldVerdict,newVerdict),changed=count>0&&newVerdict!==pending&&oldVerdict!==newVerdict
     const pressed=!!active&&selected?.oldVerdict===oldVerdict&&selected?.newVerdict===newVerdict
     return <td key={newVerdict}>{count?<MatrixButton size="sm" type="button" variant={pressed?'default':'outline'} className={`${changed?'border border-amber-400 bg-amber-100 text-amber-950 hover:bg-amber-200 dark:border-amber-500 dark:bg-amber-950 dark:text-amber-200':''} ${pressed?'ring-2 ring-current ring-offset-1':''}`} aria-label={`${label}，${count} 项${changed?'，判定变化':''}`} aria-pressed={pressed} onClick={()=>setSelected(pressed?null:{oldVerdict,newVerdict})}>{count}</MatrixButton>:<span className="muted">0</span>}</td>
    })}</tr>)}</tbody>
   </table>
  </div>
  <div className="toolbar"><p role="status">{active&&selected?`${pairName(selected.oldVerdict,selected.newVerdict)}：${shown.length} 项候选判定`:`全部候选判定：${shown.length} 项`}</p>{active&&<Button type="button" onClick={()=>setSelected(null)}>清除筛选</Button>}</div>
  <table aria-label="重判候选判定"><thead><tr><th>提交</th><th>旧判定</th><th>新判定</th></tr></thead>
   <tbody>{shown.map((row,i)=><tr key={typeof row.judging_id==='string'?row.judging_id:i}>
    <td>{typeof row.judging_id==='string'&&typeof row.submission_id==='string'?<Link to="/jury/submissions/$id" params={{id:row.submission_id}} search={{judging_id:row.judging_id}}>{row.submission_id}</Link>:str(row.submission_id)}</td>
    <td><VerdictBadge verdict={row.old_verdict}/></td><td><VerdictBadge verdict={row.new_verdict??'pending'}/></td>
   </tr>)}</tbody>
  </table>
 </>
}
