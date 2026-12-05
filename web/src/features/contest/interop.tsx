import {useEffect,useRef,useState} from 'react'
import {useMutation,useQueryClient} from '@tanstack/react-query'
import {readEventStream} from '../../api/events'
import type {components} from '../../api/schema'
import {api,endpoint,get,raw,str,token} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'

function headers(type?:string){
 const h=new Headers(),credential=token.get()
 if(credential)h.set('Authorization',`Bearer ${credential}`)
 if(type)h.set('Content-Type',type)
 return h
}
type ArchiveProfile='setup'|'history'
type ArchiveImportResult={
 profile:ArchiveProfile;external_id:string;organizations:number;groups:number;teams:number;problems:number;
 unlinked_problems:string[];unapplied_entries?:string[];
 history?:{submissions:number;judgements:number;runs:number;clarifications:number;embedded_sources:number}
}

export function ContestArchive({id}:{id?:string}){
 const [archive,setArchive]=useState<File>(),[external,setExternal]=useState(''),[profile,setProfile]=useState<ArchiveProfile>('setup')
 const [includeSourcesFor,setIncludeSourcesFor]=useState<string>()
 const includeSources=!!id&&includeSourcesFor===id
 const client=useQueryClient()
 const receive=useMutation({mutationFn:({file,external,profile}:{file:File;external:string;profile:ArchiveProfile})=>{
  const query=new URLSearchParams()
  if(external)query.set('external_id',external)
  if(profile==='history')query.set('profile','history')
  return raw<ArchiveImportResult>('/api/contests/archive'+(query.size?'?'+query:''),{method:'POST',headers:{'Content-Type':'application/zip'},body:file})
 },onSuccess:()=>client.invalidateQueries({queryKey:['contests']})})
 const send=useMutation({mutationFn:async({contest,withSources}:{contest:string;withSources:boolean})=>{
  const path=`/api/contests/${encodeURIComponent(contest)}/archive`+(withSources?'?include_sources=true':'')
  const resp=await fetch(endpoint+path,{headers:headers()})
  if(!resp.ok)throw Error(`无法导出赛事（${resp.status}）`)
  const file=URL.createObjectURL(await resp.blob()),a=document.createElement('a');a.href=file;a.download=`contest-${contest}.zip`;a.click();setTimeout(()=>URL.revokeObjectURL(file),1000)
 }})
 return <Panel title="Contest Archive"><ErrorInfo error={receive.error||send.error}/><form className="form-row" onSubmit={e=>{e.preventDefault();if(archive)receive.mutate({file:archive,external,profile})}}>
 <label>归档 ZIP<Input type="file" accept=".zip,application/zip" required onChange={e=>setArchive(e.target.files?.[0])}/></label>
 <label>覆盖外部赛事 ID<Input value={external} onChange={e=>setExternal(e.target.value)}/></label>
 <label>导入内容<select value={profile} disabled={receive.isPending} onChange={e=>setProfile(e.target.value==='history'?'history':'setup')}>
  <option value="setup">比赛配置</option><option value="history">历史比赛</option>
 </select></label>
 <Button disabled={!archive||receive.isPending}>导入</Button>
 <label className="flex items-center gap-2"><input type="checkbox" checked={includeSources} disabled={!id||send.isPending} onChange={e=>setIncludeSourcesFor(e.target.checked?id:undefined)}/>包含提交源码</label>
 <Button type="button" disabled={!id||send.isPending} onClick={()=>{if(id){send.mutate({contest:id,withSources:includeSources});setIncludeSourcesFor(undefined)}}}>导出当前比赛</Button></form>
 {profile==='history'&&<p className="muted">作为只读历史导入，保留原有有效裁决、测试点结果与澄清，不重新判题。</p>}
 {receive.data&&<ArchiveImportSummary result={receive.data}/>}</Panel>
}
function ArchiveImportSummary({result}:{result:ArchiveImportResult}){
 return <div role="status">
  <p>{result.profile==='history'?'历史比赛已导入。':'比赛配置已导入。'}外部赛事 ID：{result.external_id}。队伍 {result.teams} 支，分组 {result.groups} 个，机构 {result.organizations} 个，已关联题目 {result.problems} 道。</p>
  {result.history&&<p>提交 {result.history.submissions} 份，裁决 {result.history.judgements} 条，测试点结果 {result.history.runs} 条，澄清 {result.history.clarifications} 条，内嵌源码 {result.history.embedded_sources} 份。</p>}
  {!!result.unlinked_problems.length&&<p>未关联题目：{result.unlinked_problems.join('、')}。</p>}
  {!!result.unapplied_entries?.length&&<p>未导入的归档项：{result.unapplied_entries.join('、')}。</p>}
 </div>
}
export function ShadowDifferences({id}:{id?:string}){
 return id?<ShadowWorkspace key={id} id={id}/>:<Empty label="请选择比赛。"/>
}
type ShadowSource='feed'|'archive'
function ShadowWorkspace({id}:{id:string}){
 const [source,setSource]=useState<ShadowSource>('feed')
 const [file,setFile]=useState<File>(),[mapping,setMapping]=useState<File>()
 const [external,setExternal]=useState(''),[live,setLive]=useState<'idle'|'connecting'|'connected'|'ended'>('idle'),[latest,setLatest]=useState<components['schemas']['ShadowDiff']>(),[liveError,setLiveError]=useState<unknown>()
 const abort=useRef<AbortController|null>(null)
 useEffect(()=>()=>abort.current?.abort(),[id])
 async function follow(){
  if(!mapping)return
  abort.current?.abort()
  const ctrl=new AbortController();abort.current=ctrl
  setLive('connecting');setLatest(undefined);setLiveError(undefined)
  try{
   const data={...JSON.parse(await mapping.text()),external_contest:external}
   const r=await fetch(endpoint+`/api/contests/${id}/shadow-live`,{method:'POST',headers:headers('application/json'),body:JSON.stringify(data),signal:ctrl.signal})
   if(r.ok&&!ctrl.signal.aborted)setLive('connected')
   await readEventStream(r,event=>{
    if(ctrl.signal.aborted)return
    if(event.kind==='diff'){setLatest(JSON.parse(event.data));setLiveError(undefined)}
    if(event.kind==='error'||event.kind==='unavailable')setLiveError(event.data)
   })
  }catch(error){if(!ctrl.signal.aborted)setLiveError(error)}
  finally{if(abort.current===ctrl&&!ctrl.signal.aborted)setLive('ended')}
 }
 function stop(){abort.current?.abort();setLive('idle')}
 const m=useMutation({mutationFn:async(input:{file:File;mapping:File;source:ShadowSource})=>{
  const text=await input.mapping.text()
  if(input.source==='archive'){
   const form=new FormData()
   form.append('archive',input.file)
   form.append('mapping',text)
   return raw<components['schemas']['ShadowDiff']>('/api/contests/'+encodeURIComponent(id)+'/shadow-differences/archive',{method:'POST',body:form})
  }
  const body={...JSON.parse(text),event_feed:await input.file.text()}
  return get(await api.POST('/api/contests/{id}/shadow-differences',{params:{path:{id}},body}))
 },onSuccess:()=>setLatest(undefined)})
 const result=latest??m.data
 return <><h1>Shadow 差异</h1><Panel title="与外部 CCS 数据对比">
 <ErrorInfo error={m.error||liveError}/>
 <form className="form-row" onSubmit={e=>{e.preventDefault();if(file&&mapping)m.mutate({file,mapping,source})}}>
 <label>对比数据源<select value={source} onChange={e=>{setSource(e.target.value as ShadowSource);setFile(undefined)}}>
  <option value="feed">Event Feed NDJSON</option><option value="archive">CCS 归档 ZIP</option>
 </select></label>
 <label>{source==='archive'?'外部 CCS 归档 ZIP':'外部 Event Feed NDJSON'}
  <Input key={source} type="file" accept={source==='archive'?'.zip,application/zip':'.ndjson,.jsonl,text/plain'} onChange={e=>setFile(e.target.files?.[0])} required/>
 </label>
 <label>提交及队伍 ID 映射 JSON<Input type="file" accept=".json,application/json" onChange={e=>setMapping(e.target.files?.[0])} required/></label>
 <Button disabled={!file||!mapping||m.isPending||live==='connected'||live==='connecting'}>计算差异</Button></form>
 <p className="muted">映射 JSON 需含 submission_ids，可选 team_ids。Event Feed 文件对比另支持 external_board。</p>
 <div className="toolbar"><label>上游赛事 ID<Input value={external} onChange={e=>setExternal(e.target.value)}/></label>
 <Button type="button" disabled={!mapping||!external||m.isPending||live==='connecting'||live==='connected'} onClick={()=>void follow()}>连接已配置的上游</Button>
 {(live==='connected'||live==='connecting')&&<Button type="button" onClick={stop}>停止实时对比</Button>}
 {live!=='idle'&&<span role="status">{live==='connected'?'实时对比中':live==='connecting'?'连接中…':'上游流已结束'}</span>}</div>
 </Panel>{result&&<>
 <Panel title="判定差异"><div className="table-wrap"><table><thead><tr><th>外部提交</th><th>本地提交</th><th>外部判定</th><th>本地判定</th></tr></thead><tbody>{result.verdicts.map(x=><tr key={x.external_submission_id}><td>{x.external_submission_id}</td><td>{x.local_submission_id}</td><td>{x.external_present?str(x.external_verdict):'缺失'}</td><td>{x.local_present?str(x.local_verdict):'缺失'}</td></tr>)}</tbody></table></div></Panel>
 <ShadowScoreDiff scores={result.scores}/>
 </>}</>
}

function ShadowScoreDiff({scores}:{scores:components['schemas']['ScoreDiff'][]}){
 const points=scores.filter(row=>'external_score' in row)
 const passFail=scores.filter(row=>'external_solved' in row)
 return <Panel title="榜单差异">
  {!scores.length&&<Empty label="无榜单差异。"/>}
  {!!points.length&&<div className="table-wrap"><table aria-label="分数制榜单差异">
   <thead><tr><th>队伍</th><th>排名（外部 / 本地）</th><th>分数（外部 / 本地）</th></tr></thead>
   <tbody>{points.map(row=><tr key={row.external_team_id}>
    <td>{row.external_team_id} / {row.local_team_id}</td><td>{row.external_rank} / {str(row.local_rank)}</td><td>{row.external_score} / {str(row.local_score)}</td>
   </tr>)}</tbody>
  </table></div>}
  {!!passFail.length&&<div className="table-wrap"><table aria-label="通过制榜单差异">
   <thead><tr><th>队伍</th><th>排名（外部 / 本地）</th><th>解题数（外部 / 本地）</th><th>罚时（外部 / 本地）</th></tr></thead>
   <tbody>{passFail.map(row=><tr key={row.external_team_id}>
    <td>{row.external_team_id} / {row.local_team_id}</td><td>{row.external_rank} / {str(row.local_rank)}</td><td>{row.external_solved} / {str(row.local_solved)}</td><td>{row.external_penalty} / {str(row.local_penalty)}</td>
   </tr>)}</tbody>
  </table></div>}
 </Panel>
}
