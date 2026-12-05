import {useState} from 'react'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {api,get,str,raw} from '../../api/client'
import type {components} from '../../api/schema'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {useContest} from './context'
import {ContestCatalogUnavailable,useContestProblems} from './problem-catalog'

export function useClarifications(id:string){
 return useQuery({queryKey:['contests',id,'clarifications'],enabled:!!id,queryFn:async()=>get(await api.GET('/api/contests/{id}/clarifications',{params:{path:{id}}}))})
}
export function Clarifications({jury=false}:{jury?:boolean}){
 const id=useContest()?.id||'',client=useQueryClient()
 const [body,setBody]=useState(''),[reply,setReply]=useState(''),[published,setPublished]=useState(false),[problem,setProblem]=useState('')
 const queryKey=['contests',id,'clarifications']
 const q=useClarifications(id)
 const problems=useContestProblems(id)
 const catalogError=(!jury&&problems.error instanceof ContestCatalogUnavailable)?null:problems.error
 const claim=useMutation({mutationFn:async(clarification:string)=>get(await api.POST('/api/contests/{id}/clarifications/{clarification}/claim',{params:{path:{id,clarification}}})),onSuccess:()=>client.invalidateQueries({queryKey})})
 const read=useMutation({mutationFn:async(clarification:string)=>get(await api.POST('/api/contests/{id}/clarifications/{clarification}/read',{params:{path:{id,clarification}}})),onSuccess:()=>client.invalidateQueries({queryKey})})
 const m=useMutation({mutationFn:async()=>get(await api.POST('/api/contests/{id}/clarifications',{params:{path:{id}},body:{body,problem_id:problem||undefined,reply_to_id:reply||undefined,published:jury?published:undefined}})),onSuccess:async()=>{setBody('');setReply('');await client.invalidateQueries({queryKey})}})
 type Message=components['schemas']['ClarificationDto']
 const rows=q.data??[]
 const card=(x:Message)=><article className="panel" key={x.id}><div className="toolbar"><strong>{x.published?'公告':x.reply_to_id?'回复':'澄清'}</strong>{x.unread&&<span className="status frozen">未读</span>}{x.claim_user_id&&<span className="status">已认领</span>}<small className="muted">{x.created_at}</small></div>
 <p className={jury?'break-words':undefined}>{x.body}</p>{x.unread&&<Button disabled={read.isPending} onClick={()=>read.mutate(x.id)}>标记已读</Button>}
 {jury&&!x.reply_to_id&&<div className="toolbar"><Button type="button" onClick={()=>{setReply(x.id);setProblem(x.problem_id??'')}}>回复</Button>{!x.claim_user_id&&<Button type="button" disabled={claim.isPending} onClick={()=>claim.mutate(x.id)}>认领</Button>}</div>}</article>
 const lanes=[
  {key:'unclaimed',label:'未认领',items:[] as Message[]},
  {key:'claimed',label:'已认领',items:[] as Message[]},
  {key:'replied',label:'已回复',items:[] as Message[]}
 ] as const
 const notices:Message[]=[]
 const children=new Map<string,Message[]>()
 if(jury){
  for(const row of rows){
   if(!row.reply_to_id)continue
   const siblings=children.get(row.reply_to_id)
   if(siblings)siblings.push(row)
   else children.set(row.reply_to_id,[row])
  }
  for(const row of rows){
   if(row.reply_to_id)continue
   if(row.published||!row.team_id)notices.push(row)
   else lanes[children.has(row.id)?2:row.claim_user_id?1:0].items.push(row)
  }
 }
 const thread=(root:Message)=>{
  const messages=[root]
  for(let i=0;i<messages.length;i++)for(const child of children.get(messages[i].id)??[])messages.push(child)
  return <div className="stack" key={root.id}>{messages.map(card)}</div>
 }
 return <Panel title="澄清与公告"><ErrorInfo error={q.error||m.error||claim.error||read.error||catalogError}/>
 {jury?<><div className="grid gap-3 lg:grid-cols-3">{lanes.map(lane=><section className="min-w-0 stack" key={lane.key} aria-labelledby={`clarifications-${lane.key}`}>
  <h3 id={`clarifications-${lane.key}`}>{lane.label} <span className="status">{lane.items.length}</span></h3>
  {q.data&&(!lane.items.length?<Empty/>:lane.items.map(thread))}
 </section>)}</div>
 {notices.length>0&&<section className="stack" aria-labelledby="clarifications-notices"><h3 id="clarifications-notices">公告与通知</h3>{notices.map(thread)}</section>}</>:
 <>{q.data&&rows.length===0&&<Empty/>}{rows.map(card)}</>}
 {id&&<form className="stack" onSubmit={e=>{e.preventDefault();m.mutate()}}>
 <label>题目<select aria-label="澄清题目" value={problem} onChange={e=>setProblem(e.target.value)}><option value="">常规</option>{problems.data?.map(p=><option key={p.id} value={p.id}>{p.label}</option>)}</select></label>
 <label>{reply?`回复 ${reply}`:jury?'发布澄清':'提问'}<textarea value={body} onChange={e=>setBody(e.target.value)} required/></label>
 {reply&&<Button type="button" onClick={()=>setReply('')}>取消回复</Button>}
 {jury&&<label className="flex items-center"><input type="checkbox" checked={published} onChange={e=>setPublished(e.target.checked)}/>公开</label>}
 <Button className="primary" disabled={m.isPending}>发送</Button></form>}</Panel>
}

function useOperations<T>(kind:string){
 const id=useContest()?.id||''
 const url='/api/contests/'+encodeURIComponent(id)+'/'+kind
 const client=useQueryClient()
 const key=['contests',id,kind]
 const q=useQuery({queryKey:key,enabled:!!id,queryFn:()=>raw<T[]>(url)})
 return {id,url,q,refresh:()=>client.invalidateQueries({queryKey:key})}
}
type Balloon=components['schemas']['BalloonDto']
export function Balloons(){
 const {id,url,q}=useOperations<Balloon>('balloons')
 const [location,setLocation]=useState(''),[showDelivered,setShowDelivered]=useState(false)
 const [color,setColor]=useState('')
 const m=useMutation({mutationFn:(x:string)=>raw(url+'/'+encodeURIComponent(x)+'/deliver',{method:'POST'})})
 const colors=[...new Set(q.data?.flatMap(x=>x.color?[x.color]:[])??[])].sort()
 const activeColor=colors.includes(color)?color:''
 const rows=q.data?.filter(x=>(showDelivered||!x.delivered_at)&&(!location||x.location?.includes(location))&&(!activeColor||x.color===activeColor))
 return <><h1>气球工作台</h1><ErrorInfo error={q.error||m.error}/>{!id?<Empty label="请选择比赛。"/>:<>
 <div className="toolbar"><Input value={location} onChange={e=>setLocation(e.target.value)} placeholder="座位区" aria-label="座位区"/>
  <select aria-label="题色" value={activeColor} onChange={e=>setColor(e.target.value)}>
   <option value="">全部题色</option>{colors.map(value=><option key={value} value={value}>{value}</option>)}
  </select>
  <label className="flex items-center"><input type="checkbox" checked={showDelivered} onChange={e=>setShowDelivered(e.target.checked)}/>显示已发放</label>
  <Button onClick={()=>q.refetch()}>刷新</Button></div>
 <table aria-label="气球发放"><thead><tr><th>队伍</th><th>座位</th><th>题目</th><th>状态</th></tr></thead><tbody>{rows?.map(x=><tr key={x.id}><td>{x.team_name}</td><td>{str(x.location)}</td><td>{x.color&&<span style={{backgroundColor:x.color}} className="mr-2 inline-block size-3 rounded-full" role="img" aria-label={x.color}/>}{x.problem_label}{x.first_to_solve&&<span className="ml-2 status accepted">一血</span>}</td><td>{x.delivered_at?'已发放':<Button disabled={m.isPending} onClick={()=>m.mutate(x.id)}>标记发放</Button>}</td></tr>)}</tbody></table>
 </>}</>
}
type PrintJob={id:string;status:string;mime_type:string;page_count:number;created_at:string}
export function PrintJobs(){
 const {id,url,q,refresh}=useOperations<PrintJob>('print-jobs')
 const [body,setBody]=useState('')
 const m=useMutation({mutationFn:()=>raw(url,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({body})}),onSuccess:async()=>{setBody('');await refresh()}})
 return <><h1>打印</h1><ErrorInfo error={q.error||m.error}/>{!id?<Empty label="请选择比赛。"/>:<>
 <Panel title="打印文本或代码"><p id="print-quota" className="muted">每队每 60 秒可提交一次，单次最多 20 页；每 60 行或遇到换页符分页。</p><form className="stack" onSubmit={e=>{e.preventDefault();m.mutate()}}><label>打印内容<textarea aria-describedby="print-quota" required value={body} onChange={e=>setBody(e.target.value)} rows={8}/></label><Button disabled={m.isPending}>提交打印</Button></form></Panel>
 <table><thead><tr><th>时间</th><th>页数</th><th>状态</th></tr></thead><tbody>{q.data?.map(x=><tr key={x.id}><td>{x.created_at}</td><td>{x.page_count}</td><td>{x.status}</td></tr>)}</tbody></table></>}
 </>}
export {Teams} from './roster'
