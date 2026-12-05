import {useState} from 'react'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import type {components,operations} from '../../api/schema'
import {api,endpoint,get,token} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {useMe} from '../identity'
import {useContest} from './context'

type CategoryInput=components['schemas']['CategoryInput']
type AffiliationInput=components['schemas']['AffiliationInput']
type TeamRow=components['schemas']['TeamRow']
type CategoryRow=components['schemas']['CategoryRow']
type AffiliationRow=components['schemas']['AffiliationRow']
type Choice={id:string;name:string}
type AccountImportReceipt=operations['post:/api/contests/{id}/accounts.tsv']['responses'][201]['content']['application/json']
type GeneratedAccount={username:string;password:string}

export function Teams(){
 const id=useContest()?.id
 return <><h1>队伍管理</h1>{id?<Roster key={id} id={id}/>:<Empty label="请选择比赛。"/>}</>
}

const rosterKey=(id:string)=>['contests',id,'roster']
function Roster({id}:{id:string}){
 const admin=useMe().data?.roles.includes('admin')??false
 const client=useQueryClient()
 const base='/api/contests/'+encodeURIComponent(id)
 const params={path:{id}}
 const teams=useQuery({queryKey:[...rosterKey(id),'teams'],queryFn:async()=>get(await api.GET('/api/contests/{id}/teams',{params}))})
 const categories=useQuery({queryKey:[...rosterKey(id),'categories'],queryFn:async()=>get(await api.GET('/api/contests/{id}/categories',{params}))})
 const affiliations=useQuery({queryKey:[...rosterKey(id),'affiliations'],queryFn:async()=>get(await api.GET('/api/contests/{id}/affiliations',{params}))})
 async function refresh(resource?:'teams'|'categories'|'affiliations'){
  await Promise.all([
   client.invalidateQueries({queryKey:resource?[...rosterKey(id),resource]:rosterKey(id)}),
   client.invalidateQueries({queryKey:['contests',id,'scoreboard']}),
   client.invalidateQueries({queryKey:['contests',id,'scoreboard-filters']}),
  ])
 }
 const [team,setTeam]=useState<TeamRow>(),[teamKey,setTeamKey]=useState(0)
 const [category,setCategory]=useState<CategoryRow>(),[categoryKey,setCategoryKey]=useState(0)
 const [affiliation,setAffiliation]=useState<AffiliationRow>(),[affiliationKey,setAffiliationKey]=useState(0)
 const [file,setFile]=useState<File>(),[tsv,setTsv]=useState('teams')
 const [accountReceipt,setAccountReceipt]=useState<GeneratedAccount[]>([])
 const transfer=useMutation({mutationFn:async(importing:boolean)=>{
  const headers=new Headers(),credential=token.get()
  if(credential)headers.set('Authorization',`Bearer ${credential}`)
  if(importing)headers.set('Content-Type','text/plain')
  const r=await fetch(endpoint+base+'/'+tsv+'.tsv',{method:importing?'POST':'GET',headers,body:importing?file:undefined})
  if(!r.ok)throw Error((await r.text())||`TSV 操作失败（${r.status}）`)
  if(importing){
   if(tsv==='accounts'){
    const accounts:AccountImportReceipt=await r.json()
    setAccountReceipt(accounts.flatMap(({user,generated_password})=>
     generated_password?[{username:user.username,password:generated_password}]:[]))
   }
   await refresh()
   return
  }
  const link=document.createElement('a'),objectUrl=URL.createObjectURL(await r.blob());link.href=objectUrl;link.download=`${tsv}.tsv`;link.click();setTimeout(()=>URL.revokeObjectURL(objectUrl),1000)
 }})
 const clearTeam=()=>{setTeam(undefined);setTeamKey(key=>key+1)}
 const clearCategory=()=>{setCategory(undefined);setCategoryKey(key=>key+1)}
 const clearAffiliation=()=>{setAffiliation(undefined);setAffiliationKey(key=>key+1)}
 return <>
  <ErrorInfo error={teams.error||categories.error||affiliations.error}/>
  <TeamEditor key={teamKey} id={id} team={team} existing={teams.data} categories={categories.data} affiliations={affiliations.data} onClose={clearTeam} onSaved={async()=>{await refresh('teams');clearTeam()}}/>
  <Panel title="TSV 导入导出"><ErrorInfo error={transfer.error}/><div className="toolbar"><select aria-label="数据类型" value={tsv} onChange={e=>setTsv(e.target.value)}><option value="teams">队伍</option><option value="groups">分组</option>{admin&&<option value="accounts">账号</option>}</select><Input type="file" accept=".tsv,text/tab-separated-values,text/plain" onChange={e=>setFile(e.target.files?.[0])}/>
   <Button disabled={!file||transfer.isPending} onClick={()=>transfer.mutate(true)}>导入</Button>{(tsv!=='accounts'||admin)&&<Button disabled={transfer.isPending} onClick={()=>transfer.mutate(false)}>{tsv==='accounts'?'导出账号 TSV':'导出'}</Button>}</div>
   {tsv==='accounts'&&admin&&<><p className="muted">账号 TSV 的密码列留空。</p>
    {!!accountReceipt.length&&<section aria-label="本次导入生成的密码" className="stack">
     <h3>本次导入生成的密码</h3>
     <dl>{accountReceipt.map(({username,password})=><div className="toolbar" key={username}><dt>{username}</dt><dd><code>{password}</code></dd></div>)}</dl>
     <Button type="button" onClick={()=>setAccountReceipt([])}>关闭密码清单</Button>
    </section>}</>}
  </Panel>
  <div className="table-wrap"><table aria-label="队伍名单"><thead><tr><th>外部 ID</th><th>队名</th><th>座位</th><th>分组</th><th>机构</th><th>操作</th></tr></thead>
   <tbody>{teams.data?.map(x=><tr key={x.id}><td>{x.external_id}</td><td>{x.name}</td><td>{x.location||'—'}</td><td>{categories.data?.find(item=>item.id===x.category_id)?.name??'—'}</td><td>{affiliations.data?.find(item=>item.id===x.affiliation_id)?.name??'—'}</td><td><Button aria-label={`编辑队伍 ${x.name}`} onClick={()=>{setTeam(x);setTeamKey(key=>key+1)}}>编辑</Button></td></tr>)}</tbody>
  </table></div>
  <Panel title="队伍分组">
   <CategoryEditor key={categoryKey} id={id} item={category} existing={categories.data} onClose={clearCategory} onSaved={async()=>{await refresh('categories');clearCategory()}}/>
   <div className="table-wrap"><table aria-label="队伍分组"><thead><tr><th>外部 ID</th><th>名称</th><th>颜色</th><th>属性</th><th>操作</th></tr></thead>
    <tbody>{categories.data?.map(x=><tr key={x.id}><td>{x.external_id}</td><td>{x.name}</td><td>{x.color||'—'}</td><td>{[x.hidden&&'隐藏',x.unofficial&&'非正式'].filter(Boolean).join('、')||'—'}</td><td><Button aria-label={`编辑分组 ${x.name}`} onClick={()=>{setCategory(x);setCategoryKey(key=>key+1)}}>编辑</Button></td></tr>)}</tbody>
   </table></div>
  </Panel>
  <Panel title="参赛机构">
   <AffiliationEditor key={affiliationKey} id={id} item={affiliation} existing={affiliations.data} onClose={clearAffiliation} onSaved={async()=>{await refresh('affiliations');clearAffiliation()}}/>
   <div className="table-wrap"><table aria-label="参赛机构"><thead><tr><th>外部 ID</th><th>名称</th><th>简称</th><th>操作</th></tr></thead>
    <tbody>{affiliations.data?.map(x=><tr key={x.id}><td>{x.external_id}</td><td>{x.name}</td><td>{x.short_name||'—'}</td><td><Button aria-label={`编辑机构 ${x.name}`} onClick={()=>{setAffiliation(x);setAffiliationKey(key=>key+1)}}>编辑</Button></td></tr>)}</tbody>
   </table></div>
  </Panel>
 </>
}

function ChoiceSelect({label,value,options,onChange,disabled}:{label:string;value:string;options:Choice[]|undefined;onChange:(v:string)=>void;disabled?:boolean}){
 return <label>{label}<select value={value} disabled={!options||disabled} onChange={e=>onChange(e.target.value)}>
  <option value="">未设置</option>{options?.map(row=><option key={row.id} value={row.id}>{row.name}</option>)}
 </select></label>
}

function editedOptional(value:string,initial?:string|null,current?:string|null){
 return value===(initial??'')?(current??null):(value||null)
}

function TeamEditor({id,team,existing,categories,affiliations,onSaved,onClose}:{id:string;team?:TeamRow;existing?:TeamRow[];categories?:Choice[];affiliations?:Choice[];onSaved:()=>Promise<void>;onClose:()=>void}){
 const [external,setExternal]=useState(team?.external_id??''),[name,setName]=useState(team?.name??''),[location,setLocation]=useState(team?.location??'')
 const [category,setCategory]=useState(team?.category_id??''),[affiliation,setAffiliation]=useState(team?.affiliation_id??'')
 const duplicate=!team&&existing?.some(row=>row.external_id===external)
 const m=useMutation({mutationFn:async()=>{
  const current=team?(existing?.find(row=>row.id===team.id)??team):undefined
  return get(await api.PUT('/api/contests/{id}/teams',{params:{path:{id}},body:{
   external_id:team?.external_id??external,name,user_id:current?.user_id??null,
   location:editedOptional(location,team?.location,current?.location),
   category_id:editedOptional(category,team?.category_id,current?.category_id),
   affiliation_id:editedOptional(affiliation,team?.affiliation_id,current?.affiliation_id),
  }}))
 },onSuccess:onSaved})
 return <Panel title={team?`编辑队伍：${team.name}`:'录入队伍'}>
  <ErrorInfo error={m.error}/>
  <form className="form-row" onSubmit={e=>{e.preventDefault();if(existing&&!duplicate)m.mutate()}}>
   <Input placeholder="外部 ID" aria-label="外部 ID" required readOnly={!!team} value={external} onChange={e=>setExternal(e.target.value)}/>
   <Input placeholder="队名" aria-label="队名" required value={name} onChange={e=>setName(e.target.value)}/>
   <Input placeholder="座位" aria-label="座位" value={location} onChange={e=>setLocation(e.target.value)}/>
   <ChoiceSelect label="队伍分组" value={category} options={categories} onChange={setCategory} disabled={m.isPending}/>
   <ChoiceSelect label="队伍机构" value={affiliation} options={affiliations} onChange={setAffiliation} disabled={m.isPending}/>
   <Button disabled={!existing||!!duplicate||m.isPending}>保存队伍</Button>{team&&<Button type="button" disabled={m.isPending} onClick={onClose}>取消编辑队伍</Button>}
  </form>
  {duplicate&&<p className="muted">该外部 ID 已存在，请从队伍名单中编辑。</p>}
 </Panel>
}

function CategoryEditor({id,item,existing,onSaved,onClose}:{id:string;item?:CategoryRow;existing?:CategoryRow[];onSaved:()=>Promise<void>;onClose:()=>void}){
 const [draft,setDraft]=useState<CategoryInput>(()=>({external_id:item?.external_id??'',name:item?.name??'',color:item?.color??null,hidden:item?.hidden??false,unofficial:item?.unofficial??false}))
 const duplicate=!item&&existing?.some(row=>row.external_id===draft.external_id)
 const m=useMutation({mutationFn:async()=>get(await api.PUT('/api/contests/{id}/categories',{params:{path:{id}},body:draft})),onSuccess:onSaved})
 return <><ErrorInfo error={m.error}/><form className="form-row" onSubmit={e=>{e.preventDefault();if(existing&&!duplicate)m.mutate()}}>
  <label>分组外部 ID<Input required readOnly={!!item} value={draft.external_id} onChange={e=>setDraft({...draft,external_id:e.target.value})}/></label>
  <label>分组名称<Input required value={draft.name} onChange={e=>setDraft({...draft,name:e.target.value})}/></label>
  <label>分组颜色<Input value={draft.color??''} onChange={e=>setDraft({...draft,color:e.target.value||null})}/></label>
  <label className="flex items-center gap-2"><input type="checkbox" checked={draft.hidden} onChange={e=>setDraft({...draft,hidden:e.target.checked})}/>隐藏分组</label>
  <label className="flex items-center gap-2"><input type="checkbox" checked={draft.unofficial} onChange={e=>setDraft({...draft,unofficial:e.target.checked})}/>非正式分组</label>
  <Button disabled={!existing||!!duplicate||m.isPending}>保存分组</Button>{item&&<Button type="button" disabled={m.isPending} onClick={onClose}>取消编辑分组</Button>}
 </form>{duplicate&&<p className="muted">该外部 ID 已存在，请从分组列表中编辑。</p>}</>
}

function AffiliationEditor({id,item,existing,onSaved,onClose}:{id:string;item?:AffiliationRow;existing?:AffiliationRow[];onSaved:()=>Promise<void>;onClose:()=>void}){
 const [draft,setDraft]=useState<AffiliationInput>(()=>({external_id:item?.external_id??'',name:item?.name??'',short_name:item?.short_name??null}))
 const duplicate=!item&&existing?.some(row=>row.external_id===draft.external_id)
 const m=useMutation({mutationFn:async()=>get(await api.PUT('/api/contests/{id}/affiliations',{params:{path:{id}},body:draft})),onSuccess:onSaved})
 return <><ErrorInfo error={m.error}/><form className="form-row" onSubmit={e=>{e.preventDefault();if(existing&&!duplicate)m.mutate()}}>
  <label>机构外部 ID<Input required readOnly={!!item} value={draft.external_id} onChange={e=>setDraft({...draft,external_id:e.target.value})}/></label>
  <label>机构名称<Input required value={draft.name} onChange={e=>setDraft({...draft,name:e.target.value})}/></label>
  <label>机构简称<Input value={draft.short_name??''} onChange={e=>setDraft({...draft,short_name:e.target.value||null})}/></label>
  <Button disabled={!existing||!!duplicate||m.isPending}>保存机构</Button>{item&&<Button type="button" disabled={m.isPending} onClick={onClose}>取消编辑机构</Button>}
 </form>{duplicate&&<p className="muted">该外部 ID 已存在，请从机构列表中编辑。</p>}</>
}
