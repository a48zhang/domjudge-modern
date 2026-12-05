import {useEffect,useState} from 'react'
import {useQuery,useMutation,useQueryClient} from '@tanstack/react-query'
import {Link} from '@tanstack/react-router'
import type {components} from '../../api/schema'
import {api,get,raw,str,token,endpoint,type RecordData} from '../../api/client'
import {Button,Empty,ErrorInfo,Input,Panel} from '../../components/ui/primitives'

export const useProblems=()=>useQuery({queryKey:['problems'],queryFn:async()=>get(await api.GET('/api/problems'))})
export const useLanguages=()=>useQuery({queryKey:['problems','languages'],queryFn:async()=>get(await api.GET('/api/problems/languages'))})
export function Problems({jury=false}:{jury?:boolean}){
 const q=useProblems(),c=useQueryClient()
 const [selected,setSelected]=useState(''),[external,setExternal]=useState(''),[file,setFile]=useState<File>()
 const create=useMutation({mutationFn:async()=>get(await api.POST('/api/problems',{body:{external_id:external,name:external,visibility:'private'}})),onSuccess:async(d)=>{if(typeof d?.id==='string')setSelected(d.id);setExternal('');await c.invalidateQueries({queryKey:['problems']})}})
 const upload=useMutation({mutationFn:async()=>raw<components['schemas']['ImportedVersion']>('/api/problems/'+encodeURIComponent(selected)+'/versions',{method:'POST',headers:{'Content-Type':'application/zip'},body:file}),onSuccess:async()=>{setFile(undefined);await c.invalidateQueries({queryKey:['problems']})}})
 const current=q.data?.find(x=>x.id===selected)
 return <><h1>{jury?'题目与题包':'题目'}</h1><ErrorInfo error={q.error||create.error||upload.error}/>
 {jury&&<Panel title="题包管理"><div className="stack">
 <form className="form-row" onSubmit={e=>{e.preventDefault();create.mutate()}}><Input value={external} onChange={e=>setExternal(e.target.value)} placeholder="题目外部 ID" aria-label="题目外部 ID" required/><Button disabled={create.isPending}>创建题目</Button></form>
 <form className="form-row" onSubmit={e=>{e.preventDefault();upload.mutate()}}><select value={selected} onChange={e=>setSelected(e.target.value)} required aria-label="选择目标题目"><option value="">选择题目</option>{q.data?.map(x=><option key={str(x.id)} value={str(x.id)}>{str(x.external_id)}</option>)}</select><Input type="file" accept=".zip,application/zip" onChange={e=>setFile(e.target.files?.[0])} required/><Button disabled={!file||!selected||upload.isPending}>上传题包版本</Button></form>
 {upload.isSuccess&&<p role="status">题包版本已上传。{upload.data.reference_verification&& <span> 标程验证：{upload.data.reference_verification.status}（{upload.data.reference_verification.found} 份）。</span>}</p>}
 </div></Panel>}
 {!q.data?.length&&q.isSuccess&&<Empty label="暂无题目"/>}
 <div className="table-wrap"><table><thead><tr><th>题目</th><th>版本</th>{jury&&<th>可见性</th>}</tr></thead><tbody>{q.data?.map(x=><tr key={str(x.id)}><td><Button onClick={()=>setSelected(str(x.id))}>{str(x.name??x.external_id)}</Button></td><td>{str(x.active_version_id)}</td>{jury&&<td>{str(x.visibility)}</td>}</tr>)}</tbody></table></div>{jury&&current&&<ProblemMetadata key={current.id} problem={current}/>} {selected&&jury&&<Versions key={selected} id={selected} activeVersion={current?.active_version_id}/>} {selected&&<Materials id={selected}/>}</>
}
function ProblemMetadata({problem}:{problem:components['schemas']['Problem']}){
 const client=useQueryClient()
 const [name,setName]=useState(problem.name),[externalId,setExternalId]=useState(problem.external_id),[visibility,setVisibility]=useState(problem.visibility)
 const save=useMutation({
  mutationFn:async()=>get(await api.PUT('/api/problems/{id}',{params:{path:{id:problem.id}},body:{name,external_id:externalId,visibility}})),
  onSuccess:()=>client.invalidateQueries({queryKey:['problems']}),
 })
 return <Panel title="题目信息"><ErrorInfo error={save.error}/>
 <form className="form-row" onSubmit={e=>{e.preventDefault();save.mutate()}}>
  <label>题目名称<Input value={name} onChange={e=>setName(e.target.value)} required/></label>
  <label>外部 ID<Input value={externalId} onChange={e=>setExternalId(e.target.value)} required/></label>
  <label>可见性<select aria-label="可见性" value={visibility} onChange={e=>setVisibility(e.target.value)}><option value="private">私有</option><option value="public">公开</option></select></label>
  <Button disabled={save.isPending}>保存题目信息</Button>
 </form></Panel>
}
export function Catalog({type}:{type:'languages'|'executables'}){
 const q=useQuery({queryKey:['problems',type],queryFn:async()=>type==='languages'?get(await api.GET('/api/problems/languages')):get(await api.GET('/api/problems/executables'))})
 const lang=type==='languages'
 return <><h1>{lang?'语言':'可执行文件'}</h1><ErrorInfo error={q.error}/>{lang?<LanguageForm/>:<ExecutableForm/>}<table><thead><tr><th>{lang?'语言名称':'类型'}</th><th>{lang?'文件后缀':'SHA-256'}</th><th>ID</th></tr></thead><tbody>{q.data?.map((x:RecordData)=><tr key={str(x.id)}><td>{str(lang?x.name:x.type)}</td><td>{str(lang?x.extensions:x.sha256)}</td><td>{str(x.id)}</td></tr>)}</tbody></table></>
}

type BlobInfo=components['schemas']['Blob']
export function Materials({id,contestId,publicOnly=false}:{id:string;contestId?:string;publicOnly?:boolean}){
 const base='/api/problems/'+encodeURIComponent(id)
 const scope=contestId?'?'+new URLSearchParams({contest_id:contestId,...(publicOnly?{public_only:'true'}:{})}):''
 const [preview,setPreview]=useState<string>()
 const q=useQuery({queryKey:['problems',id,'materials',contestId,publicOnly],queryFn:async({signal})=>
  get(await api.GET('/api/problems/{id}/materials',{params:{path:{id},query:{contest_id:contestId,public_only:publicOnly||undefined}},signal}))})
 const fetchBlob=useMutation({mutationFn:async({path,name,view}:{path:string;name:string;view?:boolean})=>{
  const headers=new Headers(),credential=token.get()
  if(credential)headers.set('Authorization',`Bearer ${credential}`)
  const data=await fetch(endpoint+path+scope,{headers})
  if(!data.ok)throw Error(`题目资料读取失败（${data.status}）`)
  const url=URL.createObjectURL(await data.blob())
  if(view){setPreview(url);return}
  const a=document.createElement('a');a.href=url;a.download=name;a.click();setTimeout(()=>URL.revokeObjectURL(url),1000)
 }})
 useEffect(()=>()=>{if(preview)URL.revokeObjectURL(preview)},[preview])
 const filename=(file:BlobInfo)=>file.path.split('/').at(-1)??file.path
 const downloadName=(file:BlobInfo)=>filename(file).replace(/\.download$/,'')
 const link=(file:BlobInfo,view=false,name=filename(file))=>fetchBlob.mutate({path:base+'/materials/'+encodeURIComponent(file.sha256),name,view})
 const interactions=q.data?.sample_interactions??[],downloads=q.data?.sample_downloads??[]
 const limits=q.data?.limits as RecordData|undefined
 return <Panel title="题面与样例"><ErrorInfo error={q.error||fetchBlob.error}/>{q.data&&<>
 <p className="muted">时间限制 {str(limits?.time_limit)} 秒 · 内存限制 {str(limits?.memory)} MiB</p>
 <div className="toolbar">{q.data.statements.map(x=><div className="row-control" key={x.path}><Button onClick={()=>link(x)}>{x.path}</Button>{x.path.toLowerCase().endsWith('.pdf')&&<Button onClick={()=>link(x,true)}>预览 PDF</Button>}</div>)}</div>
 <div className="toolbar">{q.data.attachments.map(x=><Button key={x.path} onClick={()=>link(x)}>{x.path}</Button>)}</div>
 {(q.data.samples.length>0||interactions.length>0)&&<div className="toolbar"><Button onClick={()=>fetchBlob.mutate({path:base+'/samples.zip',name:'samples.zip'})}>下载样例包</Button>{q.data.samples.map(x=><div className="row-control" key={x.id}><Button onClick={()=>link(x.input)}>{x.id} 输入</Button><Button onClick={()=>link(x.answer)}>{x.id} 输出</Button></div>)}{interactions.map(x=><Button key={x.path} onClick={()=>link(x)}>交互样例 {filename(x)}</Button>)}{downloads.map(x=><Button key={x.path} onClick={()=>link(x,false,downloadName(x))}>{downloadName(x)}</Button>)}</div>}
 </>}{preview&&<iframe title="题面 PDF" src={preview} className="h-[65vh] w-full"/>}</Panel>
}

function Versions({id,activeVersion}:{id:string;activeVersion?:string|null}){
 const client=useQueryClient()
 const [referenceVersion,setReferenceVersion]=useState<string>()
 const q=useQuery({queryKey:['problems',id,'versions'],queryFn:async()=>get(await api.GET('/api/problems/{id}/versions',{params:{path:{id}}}))})
 const active=useMutation({mutationFn:async(version_id:string)=>get(await api.PUT('/api/problems/{id}/active-version',{params:{path:{id}},body:{version_id}})),onSuccess:()=>client.invalidateQueries({queryKey:['problems']})})
 const download=useMutation({mutationFn:async(version:string)=>{
  const credential=token.get()
  const headers=credential?{Authorization:`Bearer ${credential}`}:undefined
  const resp=await fetch(endpoint+`/api/problems/${id}/versions/${version}/package.zip`,{headers})
  if(!resp.ok)throw Error(`题包下载失败（${resp.status}）`)
  const url=URL.createObjectURL(await resp.blob())
  const a=document.createElement('a');a.href=url;a.download=`problem-${version}.zip`;a.click();setTimeout(()=>URL.revokeObjectURL(url),1000)
 }})
 return <Panel title="题包版本"><ErrorInfo error={q.error||active.error||download.error}/>
 <div className="table-wrap"><table><thead><tr><th>时间</th><th>版本</th><th>校验</th><th>操作</th></tr></thead><tbody>{q.data?.map(x=><tr key={x.id}><td>{x.created_at}</td><td>{x.id}</td><td>{x.validation_mode}</td><td><div className="row-control">{x.id===activeVersion?<span>生效中</span>:<Button disabled={active.isPending} onClick={()=>active.mutate(x.id)}>启用</Button>}<Button disabled={download.isPending} onClick={()=>download.mutate(x.id)}>导出 ZIP</Button><Button aria-expanded={referenceVersion===x.id} onClick={()=>setReferenceVersion(referenceVersion===x.id?undefined:x.id)}>标程验证结果</Button></div></td></tr>)}</tbody></table></div>
 {referenceVersion&&<ReferenceResults key={referenceVersion} problemId={id} versionId={referenceVersion}/>}
 </Panel>
}
const referenceLabels={
 match:{label:'符合预期',style:'accepted'},
 mismatch:{label:'不符合预期',style:'wrong'},
 pending:{label:'判题中',style:''},
 unavailable:{label:'无判定结果',style:''},
} satisfies Record<components['schemas']['Disposition'],{label:string;style:string}>

const scoreText=({min,max}:components['schemas']['ScoreRange'])=>min===max?min:`[${min}, ${max}]`

function ReferenceResults({problemId,versionId}:{problemId:string;versionId:string}){
 const q=useQuery({
  queryKey:['problems',problemId,'versions',versionId,'references'],
  queryFn:async()=>get(await api.GET('/api/judging/problems/{problem_id}/versions/{version_id}/references',{
   params:{path:{problem_id:problemId,version_id:versionId}},
  })),
 })
 const showScores=q.data?.some(row=>row.expected_score!=null||row.actual_score!=null)??false
 return <section aria-label="标程验证结果">
  <div className="toolbar"><h3>标程验证结果</h3><span className="muted">版本 {versionId}</span>
   <Button type="button" disabled={q.isFetching} onClick={()=>q.refetch()}>刷新标程结果</Button>
  </div>
  <ErrorInfo error={q.error}/>
  {q.isPending&&<p role="status">读取标程结果…</p>}
  {q.data?.length===0&&<Empty label="该版本未包含标程。"/>}
  {!!q.data?.length&&<div className="table-wrap"><table aria-label="标程判定">
   <thead><tr><th>标程路径</th><th>预期判定</th><th>实际判定</th>{showScores&&<><th>预期分数</th><th>实际分数</th></>}<th>验证结果</th><th>详情</th></tr></thead>
   <tbody>{q.data.map(row=>{
    const {label,style}=referenceLabels[row.disposition]
    const expected=row.expected_score
    return <tr key={row.path}><td>{row.path}</td><td>{row.expected_verdicts.join(' / ')||'—'}</td><td>{row.actual_verdict??'—'}</td>
     {showScores&&<><td>{expected?scoreText(expected):'—'}</td><td>{row.actual_score??'—'}</td></>}
     <td><span className={`status ${style}`}>{label}</span></td>
     <td>{row.submission_id?<Link to="/jury/submissions/$id" params={{id:row.submission_id}} search={{judging_id:undefined}}>查看提交</Link>:'—'}
      <ReferenceExpectations testcase_expectations={row.testcase_expectations} group_score_expectations={row.group_score_expectations} message_expectations={row.message_expectations} unverified_expectations={row.unverified_expectations}/>
     </td>
    </tr>
   })}</tbody>
  </table></div>}
 </section>
}
const unverifiedLabels={group_score:'分组分数',judge_message:'判题消息'} satisfies Record<components['schemas']['UnverifiedKind'],string>

function ReferenceExpectations({testcase_expectations,group_score_expectations,message_expectations,unverified_expectations}:Pick<components['schemas']['ReferenceResult'],'testcase_expectations'|'group_score_expectations'|'message_expectations'|'unverified_expectations'>){
 if(!testcase_expectations.length&&!group_score_expectations.length&&!message_expectations.length&&!unverified_expectations.length)return null
 const scopes=new Map<string|null,{cases:components['schemas']['CaseVerification'][];scores:components['schemas']['GroupScoreVerification'][];messages:components['schemas']['MessageVerification'][];unverified:components['schemas']['UnverifiedKind'][]}>()
 function group(scope?:string|null){
  const key=scope??null
  let current=scopes.get(key)
  if(!current){current={cases:[],scores:[],messages:[],unverified:[]};scopes.set(key,current)}
  return current
 }
 for(const item of testcase_expectations)group(item.scope).cases.push(item)
 for(const item of group_score_expectations)group(item.scope).scores.push(item)
 for(const item of message_expectations)group(item.scope).messages.push(item)
 for(const item of unverified_expectations)group(item.scope).unverified.push(item.kind)
 return <details className="mt-1"><summary>测试点预期详情</summary>
  {[...scopes].map(([scope,{cases,scores,messages,unverified}])=><div key={JSON.stringify(scope)} className="mt-2">
   <strong>{scope??'整题'}</strong>
   <ul className="whitespace-normal">
    {cases.map((item,index)=>{
     const {label,style}=referenceLabels[item.disposition]
     return <li key={index}>
      {item.testcase_count} 个测试点 · <span className={`status ${style}`}>{label}</span>
      {item.permitted&&<> · 允许判定：{item.permitted.join(' / ')||'无'}</>}
      {item.required&&<> · 必须出现：{item.required.join(' / ')||'无'}</>}
     </li>
    })}
    {scores.map((item,index)=>{
     const {label,style}=referenceLabels[item.disposition]
     return <li key={`score-${index}`}>
      {item.group==null?'未匹配分组':`分组 ${item.group}`} · 预期分数：{scoreText(item.expected_score)} · 实际分数：{item.actual_score??'—'} · <span className={`status ${style}`}>{item.disposition==='unavailable'?'无法核验':label}</span>
     </li>
    })}
    {messages.map((item,index)=>{
     const {label,style}=referenceLabels[item.disposition]
     return <li key={`message-${index}`}>判题消息 · {item.testcase_count} 个测试点 · <span className={`status ${style}`}>{item.disposition==='unavailable'?'无法核验':label}</span></li>
    })}
    {unverified.map((kind,index)=><li key={`unverified-${index}`}>{unverifiedLabels[kind]}：未验证</li>)}
   </ul>
  </div>)}
 </details>
}
function LanguageForm(){
 const q=useLanguages(),client=useQueryClient()
 const [id,setId]=useState(''),[name,setName]=useState(''),[extensions,setExtensions]=useState(''),[hash,setHash]=useState(''),[factor,setFactor]=useState(1),[entry,setEntry]=useState(false),[allow,setAllow]=useState(true),[memory,setMemory]=useState(''),[output,setOutput]=useState('')
 function select(id:string){
  const x=q.data?.find(p=>p.id===id)
  setId(id);setName(x?.name??'');setExtensions(x?.extensions.join(', ')??'');setHash(x?.compile_exec_hash??'')
  setFactor(x?.time_factor??1);setEntry(x?.entry_point_required??false);setAllow(x?.allow_submit??true)
  setMemory(x?.memory_limit_mib?.toString()??'');setOutput(x?.output_limit_mib?.toString()??'')
 }
 const m=useMutation({mutationFn:async()=>{
  const body:components['schemas']['LanguageInput']={name,extensions:extensions.split(',').map(x=>x.trim()).filter(Boolean),compile_exec_hash:hash,time_factor:factor,entry_point_required:entry,allow_submit:allow,memory_limit_mib:memory?Number(memory):null,output_limit_mib:output?Number(output):null}
  return id?get(await api.PUT('/api/problems/languages/{id}',{params:{path:{id}},body})):get(await api.POST('/api/problems/languages',{body}))
 },onSuccess:()=>client.invalidateQueries({queryKey:['problems','languages']})})
 return <Panel title="语言配置"><ErrorInfo error={m.error}/><form className="stack" onSubmit={e=>{e.preventDefault();m.mutate()}}>
 <div className="form-row"><label>编辑目标<select value={id} onChange={e=>select(e.target.value)}><option value="">新建语言</option>{q.data?.map(x=><option value={x.id} key={x.id}>{x.name}</option>)}</select></label>
 <label>名称<Input value={name} onChange={e=>setName(e.target.value)} required/></label><label>后缀（逗号分隔）<Input value={extensions} onChange={e=>setExtensions(e.target.value)} required/></label><label>编译器 SHA-256<Input value={hash} onChange={e=>setHash(e.target.value)} required/></label></div>
 <div className="form-row"><label>时间倍率<Input type="number" min=".01" step=".01" value={factor} onChange={e=>setFactor(Number(e.target.value))}/></label><label>内存限制 MiB<Input type="number" min="1" value={memory} onChange={e=>setMemory(e.target.value)}/></label><label>输出限制 MiB<Input type="number" min="1" value={output} onChange={e=>setOutput(e.target.value)}/></label>
 <label className="flex items-center"><input type="checkbox" checked={entry} onChange={e=>setEntry(e.target.checked)}/>要求入口点</label><label className="flex items-center"><input type="checkbox" checked={allow} onChange={e=>setAllow(e.target.checked)}/>允许提交</label><Button disabled={m.isPending}>保存</Button></div>
 </form></Panel>
}
function ExecutableForm(){
 const client=useQueryClient()
 const [name,setName]=useState(''),[kind,setKind]=useState('compile'),[file,setFile]=useState<File>()
 const m=useMutation({mutationFn:()=>raw('/api/problems/executables?'+new URLSearchParams({name,type:kind}),{method:'POST',headers:{'Content-Type':'application/zip'},body:file}),onSuccess:()=>client.invalidateQueries({queryKey:['problems','executables']})})
 return <Panel title="上传可执行文件包"><ErrorInfo error={m.error}/><form className="form-row" onSubmit={e=>{e.preventDefault();m.mutate()}}>
 <label>名称<Input value={name} onChange={e=>setName(e.target.value)} required/></label>
 <label>类型<select value={kind} onChange={e=>setKind(e.target.value)}>{['compile','run','output_validator','input_validator'].map(x=><option key={x}>{x}</option>)}</select></label>
 <label>ZIP 文件<Input type="file" accept=".zip,application/zip" onChange={e=>setFile(e.target.files?.[0])} required/></label>
 <Button disabled={!file||m.isPending}>上传</Button></form></Panel>
}
