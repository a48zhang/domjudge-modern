import {useState} from 'react'
import {useInfiniteQuery,useMutation} from '@tanstack/react-query'
import type {components} from '../../api/schema'
import {api,get} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'

type Role=components['schemas']['Role']
type User=components['schemas']['User']
export const accountRoles=['team','jury','admin','balloon','print','judgehost','api_reader','api_writer','api_source_reader','public'] as const satisfies readonly Role[]

export function AccountEditor({account,close,saved}:{account:User;close:()=>void;saved:(user:User)=>Promise<void>}){
 const [name,setName]=useState(account.username)
 const [roles,setRoles]=useState(account.roles)
 const [addresses,setAddresses]=useState(account.ip_allowlist.join('\n'))
 const m=useMutation({
  mutationFn:async()=>get(await api.PUT('/api/identity/users/{id}',{
   params:{path:{id:account.id}},body:{username:name,roles:roles as Role[],ip_allowlist:addresses.split(/[\n,]/).map(x=>x.trim()).filter(Boolean)},
  })),
  onSuccess:saved,
 })
 return <Panel title={`编辑账号：${account.username}`}>
  <ErrorInfo error={m.error}/>
  <form className="stack" onSubmit={e=>{e.preventDefault();m.mutate()}}>
   <label>账号用户名<Input value={name} onChange={e=>setName(e.target.value)} required disabled={m.isPending}/></label>
   <fieldset disabled={m.isPending}><legend>账号角色</legend><div className="toolbar">{accountRoles.map(role=>
    <label key={role} className="flex items-center gap-1"><input type="checkbox" checked={roles.includes(role)} onChange={e=>setRoles(e.target.checked?[...roles,role]:roles.filter(item=>item!==role))}/>{role}</label>
   )}</div></fieldset>
   <label>IP 白名单<textarea value={addresses} onChange={e=>setAddresses(e.target.value)} placeholder="每行一个 IP 或 CIDR" rows={3} disabled={m.isPending}/></label>
   <div className="toolbar"><Button disabled={m.isPending}>保存账号资料</Button><Button disabled={m.isPending} type="button" onClick={close}>取消编辑</Button></div>
  </form>
 </Panel>
}

export function AuditLog(){
 const limit=50
 const q=useInfiniteQuery({
  queryKey:['identity','audit'],
  initialPageParam:undefined as string|undefined,
  queryFn:async({pageParam})=>get(await api.GET('/api/identity/audit',{params:{query:{before:pageParam,limit}}})),
  getNextPageParam:items=>items.length===limit?items.at(-1)?.id:undefined,
 })
 const entries=q.data?.pages.flat()??[]
 return <Panel title="审计日志">
  <ErrorInfo error={q.error}/>
  {q.isSuccess&&!entries.length&&<Empty label="暂无审计记录。"/>}
  {!!entries.length&&<div className="table-wrap"><table aria-label="审计日志">
   <thead><tr><th>时间</th><th>操作</th><th>操作者</th><th>对象</th><th>详情</th></tr></thead>
   <tbody>{entries.map(row=><tr key={row.id}><td><time dateTime={row.created_at}>{row.created_at}</time></td><td>{row.action}</td><td>{row.actor_id??'—'}</td><td>{row.target_id??'—'}</td>
    <td>{row.payload==null?'—':<details><summary>查看详情</summary><pre className="max-w-lg whitespace-pre-wrap break-all">{JSON.stringify(row.payload,null,2)}</pre></details>}</td>
   </tr>)}</tbody>
  </table></div>}
  {q.hasNextPage&&<Button type="button" disabled={q.isFetching} onClick={()=>q.fetchNextPage()}>加载更早的记录</Button>}
 </Panel>
}
