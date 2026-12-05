import {useState} from 'react'
import {useMutation,useQueryClient} from '@tanstack/react-query'
import {api,get,str} from '../../api/client'
import {Button,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {useHosts,useInternalErrors} from './queries'
import {hostPresenceLabels,useJudgehostPresence} from './presence'

export function Hosts(){
 const q=useHosts(),c=useQueryClient()
 const presence=useJudgehostPresence(q.data)
 const [selected,setSelected]=useState(''),[slots,setSlots]=useState(1),[restrictions,setRestrictions]=useState('{}')
 const [hostUser,setHostUser]=useState(''),[hostName,setHostName]=useState('')
 const refresh=()=>c.invalidateQueries({queryKey:['judging','hosts']})
 const m=useMutation({mutationFn:async({id,enabled}:{id:string;enabled:boolean})=>get(await api.PATCH('/api/judging/hosts/{id}',{params:{path:{id}},body:{enabled}})),onSuccess:refresh})
 const edit=useMutation({mutationFn:async()=>get(await api.PATCH('/api/judging/hosts/{id}',{params:{path:{id:selected}},body:{parallel_slots:slots,restrictions:JSON.parse(restrictions)}})),onSuccess:refresh})
 const create=useMutation({mutationFn:async()=>get(await api.POST('/api/judging/hosts',{body:{user_id:hostUser,hostname:hostName}})),onSuccess:refresh})
 return <><h1>判题节点</h1><ErrorInfo error={q.error||m.error||edit.error||create.error}/>
 <Panel title="登记节点"><form className="form-row" onSubmit={e=>{e.preventDefault();create.mutate()}}><label>主机名<Input value={hostName} onChange={e=>setHostName(e.target.value)} required/></label><label>节点用户 ID<Input value={hostUser} onChange={e=>setHostUser(e.target.value)} required/></label><Button disabled={create.isPending}>登记</Button></form></Panel>
 <table><thead><tr><th>主机</th><th>最近心跳</th><th>槽位（占用 / 总数）</th><th>状态</th><th>操作</th></tr></thead><tbody>{q.data?.map((x,index)=><tr key={str(x.id)}><td>{str(x.hostname)}</td><td>{str(x.last_heartbeat)}</td><td>{str(x.active_slots)} / {str(x.parallel_slots)}</td><td>{presence&&<span className={`status ${presence[index]==='online'?'accepted':presence[index]==='offline'?'wrong':''}`}>{hostPresenceLabels[presence[index]]}</span>}</td><td>
 <div className="row-control"><Button disabled={m.isPending} onClick={()=>m.mutate({id:str(x.id),enabled:!x.enabled})}>{x.enabled?'停用':'启用'}</Button>
 <Button onClick={()=>{setSelected(str(x.id));setSlots(typeof x.parallel_slots==='number'?x.parallel_slots:1);setRestrictions(JSON.stringify(x.restrictions??{},null,2))}}>配置</Button></div>
 </td></tr>)}</tbody></table>
 {selected&&<Panel title="节点限制"><form className="stack" onSubmit={e=>{e.preventDefault();edit.mutate()}}><label>并发槽位<Input type="number" min="1" value={slots} onChange={e=>setSlots(Number(e.target.value))} required/></label><label>限制 JSON<textarea value={restrictions} onChange={e=>setRestrictions(e.target.value)} required/></label><Button disabled={edit.isPending}>保存配置</Button></form></Panel>}
 </>
}
export function InternalErrors(){
 const q=useInternalErrors(),c=useQueryClient()
 const m=useMutation({mutationFn:async(id:string)=>get(await api.POST('/api/judging/errors/{id}/resolve',{params:{path:{id}}})),onSuccess:()=>c.invalidateQueries({queryKey:['judging','errors']})})
 return <><h1>内部错误</h1><ErrorInfo error={q.error||m.error}/><table><thead><tr><th>错误</th><th>节点</th><th>状态</th></tr></thead><tbody>{q.data?.map(x=><tr key={str(x.id)}><td>{str(x.description)}</td><td>{str(x.judgehost_id)}</td><td>{x.resolved?'已解决':<Button disabled={m.isPending} onClick={()=>m.mutate(str(x.id))}>标记解决</Button>}</td></tr>)}</tbody></table></>
}
