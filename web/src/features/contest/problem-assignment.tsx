import {useState} from 'react'
import {useMutation,useQueryClient} from '@tanstack/react-query'
import {api,get} from '../../api/client'
import type {components} from '../../api/schema'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {useProblems} from '../problems'
import {contestProblemsKey,useContestProblems} from './problem-catalog'

type Assignment=components['schemas']['ContestProblem']
type LazyMode='inherit'|'lazy'|'full'
type Draft={problem:string;shortName:string;ordinal:number;color:string;points:number;lazy:LazyMode}

const fresh=(problem=''):Draft=>({problem,shortName:'',ordinal:0,color:'',points:1,lazy:'inherit'})
const fromAssignment=(row:Assignment):Draft=>({
 problem:row.problem_id,shortName:row.short_name,ordinal:row.ordinal,color:row.color??'',points:row.points,
 lazy:row.lazy_eval_override==null?'inherit':row.lazy_eval_override?'lazy':'full',
})
const lazyModes:Record<LazyMode,string>={inherit:'默认',lazy:'惰性评测',full:'完整评测'}

export function ProblemAssignment({id,name}:{id:string;name:string}){
 const q=useContestProblems(id),catalog=useProblems(),client=useQueryClient()
 const [draft,setDraft]=useState(fresh)
 function set<K extends keyof Draft>(field:K,value:Draft[K]){setDraft(current=>({...current,[field]:value}))}
 const select=(problem:string)=>{
  const row=q.data?.find(x=>x.problem_id===problem)
  setDraft(row?fromAssignment(row):fresh(problem))
 }
 const save=useMutation({
  mutationFn:async()=>get(await api.PUT('/api/contests/{id}/problems',{params:{path:{id}},body:{
   problem_id:draft.problem,short_name:draft.shortName,ordinal:draft.ordinal,color:draft.color||null,
   points:draft.points,lazy_eval_override:draft.lazy==='inherit'?null:draft.lazy==='lazy',
  }})),
  onSuccess:async()=>{await Promise.all([
   client.invalidateQueries({queryKey:contestProblemsKey(id)}),
   client.invalidateQueries({queryKey:['contests',id,'scoreboard']}),
   client.invalidateQueries({queryKey:['contests',id,'config-check']}),
  ])},
 })
 return <Panel title={`赛事题目 · ${name}`}><ErrorInfo error={q.error||catalog.error||save.error}/>
  {q.data?.length===0&&<Empty label="尚未分配题目。"/>}
  {!!q.data?.length&&<div className="table-wrap"><table aria-label="已分配题目">
   <thead><tr><th>题号</th><th>题目</th><th>顺序</th><th>分值</th><th>操作</th></tr></thead>
   <tbody>{q.data.map(row=><tr key={row.problem_id}><td>{row.label}</td><td>{row.name}</td><td>{row.ordinal}</td><td>{row.points}</td>
    <td><Button aria-label={`编辑题目 ${row.name}`} onClick={()=>setDraft(fromAssignment(row))}>编辑</Button></td></tr>)}</tbody>
  </table></div>}
  <form className="form-row" onSubmit={e=>{e.preventDefault();save.mutate()}}>
   <label>题库题目<select value={draft.problem} disabled={q.isPending} onChange={e=>select(e.target.value)} required>
    <option value="">选择题目</option>{catalog.data?.map(row=><option key={row.id} value={row.id}>{row.name}（{row.external_id}）</option>)}
   </select></label>
   <label>题号<Input value={draft.shortName} onChange={e=>set('shortName',e.target.value)} required/></label>
   <label>顺序<Input type="number" value={draft.ordinal} onChange={e=>set('ordinal',Number(e.target.value))}/></label>
   <label>题目颜色<Input value={draft.color} onChange={e=>set('color',e.target.value)}/></label>
   <label>分值<Input type="number" min="0" value={draft.points} onChange={e=>set('points',Number(e.target.value))}/></label>
   <label>评测模式<select value={draft.lazy} onChange={e=>set('lazy',e.target.value as LazyMode)}>
    {(Object.keys(lazyModes) as LazyMode[]).map(mode=><option value={mode} key={mode}>{lazyModes[mode]}</option>)}
   </select></label>
   <Button disabled={!draft.problem||save.isPending}>保存赛事题目</Button>
  </form>
 </Panel>
}
