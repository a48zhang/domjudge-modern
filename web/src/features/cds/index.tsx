import {useEffect,useState,type FormEvent} from 'react'
import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {str,type RecordData} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {ScoreboardGrid,useContest} from '../contest'

const secretKey='domjudge.cds.access'
const endpoint=import.meta.env.VITE_CDS_API_BASE||'/cds-api'
const split=(s:string)=>s.split(',').map(v=>v.trim()).filter(Boolean)
const recordingRoute=/^\/api\/cds\/recordings\/[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}\/video$/i

function ReactionPlayback({path,credential,onClose}:{path:string;credential:string;onClose:()=>void}){
 const [source,setSource]=useState('')
 const [error,setError]=useState<Error>()
 useEffect(()=>{
  const request=new AbortController()
  let objectUrl=''
  async function load(){
   try{
    const response=await fetch(endpoint+path,{headers:{Authorization:`Bearer ${credential}`},signal:request.signal})
    if(!response.ok)throw new Error(`回放加载失败（${response.status}）`)
    const clip=await response.blob()
    if(request.signal.aborted)return
    objectUrl=URL.createObjectURL(clip)
    setSource(objectUrl)
   }catch(error){
    if(!request.signal.aborted)setError(error instanceof Error?error:new Error('回放加载失败'))
   }
  }
  void load()
  return ()=>{request.abort();if(objectUrl)URL.revokeObjectURL(objectUrl)}
 },[path,credential])
 return <Panel title="反应视频回放">
  <ErrorInfo error={error}/>
  {source?<video aria-label="反应视频" controls playsInline src={source} onError={()=>setError(new Error('视频无法播放'))}/>:!error&&<p role="status">正在加载回放</p>}
  <Button onClick={onClose}>关闭回放</Button>
 </Panel>
}

export function CdsPage({section}:{section:'awards'|'media'|'presentations'}){
 const contest=useContest(),external=contest?.external_id
 const [credential,setCredential]=useState(()=>sessionStorage.getItem(secretKey)??'')
 const [next,setNext]=useState(credential)
 const client=useQueryClient()
 const publicUrl=`/api/contests/${encodeURIComponent(external??'')}/${section}`
 const staffUrl=`/api/cds/contests/${encodeURIComponent(external??'')}/${section}`
 async function req<T>(path:string,method='GET',body?:unknown):Promise<T>{
  const headers=new Headers()
  if(credential)headers.set('Authorization',`Bearer ${credential}`)
  if(body!==undefined)headers.set('Content-Type','application/json')
  const resp=await fetch(endpoint+path,{method,headers,body:body===undefined?undefined:JSON.stringify(body)})
  if(!resp.ok)throw Error((await resp.text()).slice(0,400)||`CDS 请求失败（${resp.status}）`)
  return resp.status===204?undefined as T:resp.json()
 }
 const key=['cds',external,section]
 const q=useQuery({queryKey:key,enabled:!!external&&(section==='awards'||!!credential),queryFn:()=>req<RecordData[]>(section==='awards'?publicUrl:staffUrl)})
 const mutation=useMutation({mutationFn:({path='',method='POST',data}:{path?:string;method?:string;data:unknown})=>req<RecordData>(staffUrl+path,method,data),onSuccess:()=>client.invalidateQueries({queryKey:key})})
 const [id,setId]=useState(''),[citation,setCitation]=useState(''),[teams,setTeams]=useState('')
 const [gold,setGold]=useState(1),[silver,setSilver]=useState(1),[bronze,setBronze]=useState(1),[fastest,setFastest]=useState(true)
 const [name,setName]=useState(''),[url,setUrl]=useState(''),[kind,setKind]=useState('team_photo'),[owner,setOwner]=useState(''),[visible,setVisible]=useState(false)
 const [playback,setPlayback]=useState<{contest:string;path:string}>()
 const [pres,setPres]=useState(''),[command,setCommand]=useState('show'),[value,setValue]=useState(''),[property,setProperty]=useState('')
 function setCredentials(e:FormEvent){e.preventDefault();const v=next.trim();setPlayback(undefined);setCredential(v);if(v)sessionStorage.setItem(secretKey,v);else sessionStorage.removeItem(secretKey);void client.invalidateQueries({queryKey:['cds']})}
 function invoke(e:FormEvent){e.preventDefault()
  if(section==='awards')mutation.mutate({method:'PUT',data:{id,citation,team_ids:split(teams),show:visible}})
  if(section==='media')mutation.mutate({data:{kind,name,url,owner_ref:owner||undefined,public:visible}})
  if(section==='presentations')mutation.mutate({data:{name}})
 }
 function send(e:FormEvent){e.preventDefault();const data=command==='show'?{type:command,presentation:value}:command==='play_reaction'?{type:command,media_id:value}:command==='set_property'?{type:command,name:property,value}:{type:command};mutation.mutate({path:'/'+encodeURIComponent(pres)+'/commands',data})}
 const title={awards:'奖项管理',media:'媒体管理',presentations:'大屏管理'}[section]
 if(!external)return <Empty label="请选择比赛。"/>
 return <><h1>{title}</h1><Panel title="CDS 管理授权"><form className="form-row" onSubmit={setCredentials}><Input type="password" aria-label="CDS 管理令牌" placeholder="CDS 管理令牌" value={next} onChange={e=>setNext(e.target.value)}/><Button>应用</Button></form></Panel>
 <ErrorInfo error={q.error||mutation.error}/>
 {credential&&<Panel title={section==='awards'?'保存奖项':section==='media'?'添加媒体':'登记大屏'}><form className="form-row" onSubmit={invoke}>
 {section==='awards'&&<><label>奖项 ID<Input value={id} onChange={e=>setId(e.target.value)} required/></label><label>获奖说明<Input value={citation} onChange={e=>setCitation(e.target.value)} required/></label><label>队伍 ID（逗号分隔）<Input value={teams} onChange={e=>setTeams(e.target.value)} required/></label></>}
 {section!=='awards'&&<label>名称<Input value={name} onChange={e=>setName(e.target.value)} required/></label>}
 {section==='media'&&<><label>媒体 URL<Input type="url" value={url} onChange={e=>setUrl(e.target.value)} required/></label><label>类型<select value={kind} onChange={e=>setKind(e.target.value)}>{['team_photo','organization_logo','banner','camera_stream','desktop_stream','reaction_video'].map(x=><option key={x}>{x}</option>)}</select></label><label>资源归属 ID<Input value={owner} onChange={e=>setOwner(e.target.value)}/></label></>}
 {section!=='presentations'&&<label className="flex items-center"><input type="checkbox" checked={visible} onChange={e=>setVisible(e.target.checked)}/>公开</label>}
 <Button disabled={mutation.isPending}>保存</Button>
 </form>{mutation.data?.token!=null&&<p>大屏令牌：{str(mutation.data.token)}</p>}</Panel>}
 {credential&&section==='awards'&&<Panel title="按榜单计算奖项"><form className="form-row" onSubmit={e=>{e.preventDefault();mutation.mutate({path:'/derive',data:{gold,silver,bronze,fastest_problem:fastest,show:visible}})}}>
 <label>金牌<Input type="number" min={0} value={gold} onChange={e=>setGold(Number(e.target.value))}/></label><label>银牌<Input type="number" min={0} value={silver} onChange={e=>setSilver(Number(e.target.value))}/></label><label>铜牌<Input type="number" min={0} value={bronze} onChange={e=>setBronze(Number(e.target.value))}/></label>
 <label className="flex items-center"><input type="checkbox" checked={fastest} onChange={e=>setFastest(e.target.checked)}/>最快解题奖</label><Button disabled={mutation.isPending}>生成奖项</Button></form></Panel>}
 {credential&&section==='presentations'&&<Panel title="给大屏发送指令"><form className="form-row" onSubmit={send}>
 <label>大屏<select value={pres} onChange={e=>setPres(e.target.value)} required><option value="">选择大屏</option>{q.data?.map(x=><option value={str(x.id)} key={str(x.id)}>{str(x.name)}</option>)}</select></label>
 <label>操作<select value={command} onChange={e=>setCommand(e.target.value)}>{['show','blank','restart','set_property','play_reaction'].map(x=><option key={x}>{x}</option>)}</select></label>
 {command==='set_property'&&<label>属性名<Input required value={property} onChange={e=>setProperty(e.target.value)}/></label>}
 {!['blank','restart'].includes(command)&&<label>参数<Input required value={value} onChange={e=>setValue(e.target.value)}/></label>}
 <Button disabled={mutation.isPending}>发送</Button></form></Panel>}
 {section==='media'&&credential&&playback?.contest===external&&<ReactionPlayback key={playback.path} path={playback.path} credential={credential} onClose={()=>setPlayback(undefined)}/>}
 <table><thead><tr><th>名称或标识</th><th>详情</th></tr></thead><tbody>{q.data?.map(x=>{
  const path=str(x.url)
  const isRecording=section==='media'&&credential&&x.kind==='reaction_video'&&recordingRoute.test(path)
  return <tr key={str(x.id)}><td>{str(x.name??x.id)}</td><td>{isRecording?<Button onClick={()=>setPlayback({contest:external,path})}>播放回放</Button>:str(x.citation??x.url??x.kind??x.status)}</td></tr>
 })}</tbody></table>
 </>
}

type CcsProblem={problem_id:string;num_judged:number;num_pending:number;solved?:boolean;time?:number;score?:number}
type CcsRow={team_id:string;rank:number;score:{num_solved?:number;total_time?:number;score?:number};problems:CcsProblem[]}
type CcsNamed={id:string;name:string;label?:string;ordinal?:number}
export function CdsScoreboard(){
 const external=useContest()?.external_id
 const q=useQuery({queryKey:['cds',external,'public-board'],enabled:!!external,queryFn:async()=>{
  const base=endpoint+`/api/contests/${encodeURIComponent(external??'')}`
  const getPublic=async<T,>(path:string):Promise<T>=>{
   const r=await fetch(base+path)
   if(!r.ok)throw new Error(`CDS 看榜失败（${r.status}）`)
   return r.json()
  }
  const [board,problems,teams]=await Promise.all([getPublic<{rows:CcsRow[]}>('/scoreboard'),getPublic<CcsNamed[]>('/problems'),getPublic<CcsNamed[]>('/teams')])
  const ordered=[...problems].sort((a,b)=>(a.ordinal??0)-(b.ordinal??0))
  const names=new Map(teams.map(x=>[x.id,x.name]))
  return {
   problems:ordered.map(x=>({id:x.id,label:x.label??x.name??x.id})),
   rows:board.rows.map(row=>{
    const values=new Map(row.problems.map(p=>[p.problem_id,p]))
    return {rank:row.rank,team_id:row.team_id,name:names.get(row.team_id)??row.team_id,hidden:false,unofficial:false,solved_count:row.score.num_solved??0,points:row.score.score??row.score.num_solved??0,penalty:row.score.total_time??0,
     cells:ordered.map(x=>{const p=values.get(x.id);return {attempts:p?.num_judged??0,pending:p?.num_pending??0,solved:p?.solved??false,time:p?.time??null,score:p?.score??0,first_to_solve:false}})}
   }),
  }
 }})
 if(!external)return <Empty label="请选择比赛。"/>
 return <><h1>CDS 公开榜单</h1><ErrorInfo error={q.error}/>{q.data&&<ScoreboardGrid board={q.data}/>}</>
}

export function CdsAwards(){return <CdsPage section="awards"/>}
export function CdsMedia(){return <CdsPage section="media"/>}
export function CdsPresentations(){return <CdsPage section="presentations"/>}
