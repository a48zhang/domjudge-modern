import {createContext,useContext,useState,type FormEvent} from 'react'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {Link,useNavigate} from '@tanstack/react-router'
import type {components} from '../../api/schema'
import {api,get,token} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {AccountEditor,AuditLog,accountRoles} from './account-admin'
import {PasswordForm} from './password'

export const useMe=()=>useQuery({queryKey:['identity','me'],queryFn:async()=>get(await api.GET('/api/identity/me'))})
export const useIdentitySettings=(enabled=true)=>useQuery({queryKey:['identity','settings'],enabled,queryFn:async()=>get(await api.GET('/api/identity/settings'))})

export const capabilitiesKey=['capabilities'] as const
export const CapabilitiesContext=createContext<{
 data?:components['schemas']['Capabilities'];error:Error|null;isPending:boolean
}>({error:null,isPending:true})

export function Registration(){
 const {data,error,isPending}=useContext(CapabilitiesContext)
 if(error)return <ErrorInfo error={error}/>
 if(isPending)return <p role="status">读取注册设置…</p>
 if(data?.registration!==true)return <Empty label="当前未开放自助注册。"/>
 return <AuthForm register/>
}

export function AuthForm({register=false}:{register?:boolean}) {
 const [username,setUsername]=useState(''),[password,setPassword]=useState('')
 const nav=useNavigate(),client=useQueryClient()
 const settings=useIdentitySettings(!register)
 const capabilities=useContext(CapabilitiesContext)
 const mutation=useMutation({mutationFn:async(method:'password'|'ip')=>{
   if(method==='ip'){
    const result=await api.POST('/api/identity/ip-login')
    if(result.response.status===401)throw new Error('当前网络未匹配可登录的队伍账号。请使用用户名和密码登录。')
    token.set(get(result).access_token)
    return
   }
   if(register) get(await api.POST('/api/identity/register',{body:{username,password}}))
   token.set(get(await api.POST('/api/identity/login',{body:{username,password}})).access_token)
 },onSuccess:async()=>{
   await client.invalidateQueries({queryKey:['identity','me']})
   const user=client.getQueryData<ReturnType<typeof useMe>['data']>(['identity','me'])
   await nav({to:user?.roles.some(r=>r==='admin'||r==='jury')?'/jury':'/team'})
 }})
 function submit(e:FormEvent){e.preventDefault();mutation.mutate('password')}
 return <div className="compact"><Panel title={register?'自助注册':'登录'}>
 <form className="stack" onSubmit={submit}>
  <label>用户名<Input value={username} onChange={e=>setUsername(e.target.value)} autoComplete="username" required /></label>
  <label>密码<Input type="password" value={password} onChange={e=>setPassword(e.target.value)} autoComplete={register?'new-password':'current-password'} required /></label>
  <ErrorInfo error={mutation.error}/><Button className="primary" disabled={mutation.isPending}>{register?'注册并登录':'登录'}</Button>
  {!register&&settings.data?.ip_binding&&<Button type="button" disabled={mutation.isPending} onClick={()=>mutation.mutate('ip')}>队伍 IP 登录</Button>}
  {!register&&capabilities.data?.registration===true&&<Link to="/register">注册账号</Link>}
 </form>
 </Panel></div>
}

export function ChangePassword(){
 const me=useMe(),settings=useIdentitySettings()
 if(me.error||settings.error)return <ErrorInfo error={me.error||settings.error}/>
 if(me.isPending||settings.isPending)return <p role="status">读取账号设置…</p>
 if(!me.data?.user_id)return <p>请<Link to="/login">登录</Link>后修改密码。</p>
 if(!settings.data?.self_password_change)return <Empty label="当前未开放自助修改密码。"/>
 return <div className="compact"><PasswordForm key={me.data.user_id}/></div>
}

type Settings=components['schemas']['Settings']

function AccountSettings(){
 const q=useIdentitySettings(),client=useQueryClient()
 const [draft,setDraft]=useState<Settings>()
 const saved=q.data, value=draft??saved
 const m=useMutation({
  mutationFn:async(settings:components['schemas']['SettingsUpdate'])=>get(await api.PUT('/api/identity/settings',{body:settings})),
  onSuccess:settings=>{
   if(saved?.self_registration!==settings.self_registration)void client.invalidateQueries({queryKey:capabilitiesKey})
   client.setQueryData(['identity','settings'],settings);setDraft(undefined);void client.invalidateQueries({queryKey:['identity','audit']})
  },
 })
 const changed=!!saved&&!!draft&&(Object.keys(saved) as (keyof Settings)[]).some(key=>draft[key]!==saved[key])
 function edit(key:keyof Settings,next:boolean){if(value){m.reset();setDraft({...value,[key]:next})}}
 return <Panel title="账号登录与自助设置">
  <ErrorInfo error={q.error||m.error}/>
  {saved&&value&&<form className="stack" onSubmit={e=>{e.preventDefault();m.mutate(value)}}>
   <label className="flex items-center gap-2"><input type="checkbox" checked={value.self_registration} disabled={m.isPending} onChange={e=>edit('self_registration',e.target.checked)}/>开放自助注册</label>
   <label className="flex items-center gap-2"><input type="checkbox" checked={value.self_password_change} disabled={m.isPending} onChange={e=>edit('self_password_change',e.target.checked)}/>允许自助修改密码</label>
   <label className="flex items-center gap-2"><input type="checkbox" checked={value.ip_binding} disabled={m.isPending} onChange={e=>edit('ip_binding',e.target.checked)}/>启用 IP 登录</label>
   <label className="flex items-center gap-2"><input type="checkbox" checked={value.ip_auto_bind} disabled={!value.ip_binding||m.isPending} onChange={e=>edit('ip_auto_bind',e.target.checked)}/>首次密码登录时自动绑定 IP</label>
   <p className="muted">自动绑定适用于未配置 IP 白名单的队伍账号。队伍可在绑定成功后使用 IP 登录。</p>
   <div className="toolbar"><Button disabled={!changed||m.isPending}>保存账号设置</Button>{m.isSuccess&&<span role="status">账号设置已保存。</span>}</div>
  </form>}
 </Panel>
}

export function Users() {
 const client=useQueryClient(),me=useMe(),admin=me.data?.roles.includes('admin')??false
 const q=useQuery({queryKey:['identity','users'],enabled:admin,queryFn:async()=>get(await api.GET('/api/identity/users'))})
 const [editing,setEditing]=useState<components['schemas']['User']>(),[resetAccount,setResetAccount]=useState<components['schemas']['User']>()
 const refresh=()=>Promise.all([client.invalidateQueries({queryKey:['identity','users']}),client.invalidateQueries({queryKey:['identity','audit']})])
 const [name,setName]=useState(''),[role,setRole]=useState<components['schemas']['Role']>('team')
 const patch=useMutation({mutationFn:async({id,enabled}:{id:string;enabled:boolean})=>get(await api.PATCH('/api/identity/users/{id}/enabled',{params:{path:{id}},body:{enabled}})),onSuccess:refresh})
 const add=useMutation({mutationFn:async()=>get(await api.POST('/api/identity/users/batch',{body:{accounts:[{username:name,roles:[role]}]}})),onSuccess:refresh})
 if(!admin)return <><h1>用户管理</h1>{me.isSuccess&&<Empty label="用户管理仅对管理员开放。"/>}</>
 return <><h1>用户管理</h1><ErrorInfo error={q.error||patch.error||add.error}/>
 <AccountSettings/>
 <Panel title="创建账号"><form className="form-row" onSubmit={e=>{e.preventDefault();add.mutate()}}>
 <Input aria-label="用户名" placeholder="用户名" value={name} onChange={e=>setName(e.target.value)} required/>
 <select aria-label="角色" value={role} onChange={e=>setRole(e.target.value as components['schemas']['Role'])}>{accountRoles.filter(role=>role!=='public').map(r=><option key={r}>{r}</option>)}</select><Button disabled={add.isPending}>生成账号</Button></form>
 {add.data?.map(x=><p key={x.user.id}>{x.user.username}：{x.generated_password||'未生成密码'}</p>)}</Panel>
 <div className="table-wrap"><table><thead><tr><th>用户名</th><th>角色</th><th>IP 白名单</th><th>状态</th><th>操作</th></tr></thead><tbody>{q.data?.map(x=><tr key={x.id}><td>{x.username}</td><td>{x.roles.join('、')}</td><td>{x.ip_allowlist.join('、')||'—'}</td><td><Button disabled={patch.isPending} onClick={()=>patch.mutate({id:x.id,enabled:!x.enabled})}>{x.enabled?'停用':'启用'}</Button></td><td><div className="row-control"><Button aria-label={`编辑 ${x.username}`} onClick={()=>setEditing(x)}>编辑</Button><Button aria-label={`重置密码 ${x.username}`} onClick={()=>setResetAccount(x)}>重置密码</Button></div></td></tr>)}</tbody></table></div>
 {editing&&<AccountEditor key={editing.id} account={editing} close={()=>setEditing(undefined)} saved={async updated=>{
  setEditing(undefined)
  if(updated.id===me.data?.user_id)await client.invalidateQueries({queryKey:['identity','me']})
  await refresh()
 }}/>}
 {resetAccount&&<PasswordForm key={resetAccount.id} target={resetAccount} close={()=>setResetAccount(undefined)}/>}
 <AuditLog/>
 </>
}
