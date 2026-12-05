import {useRef,useState} from 'react'
import {useMutation,useQueryClient} from '@tanstack/react-query'
import {api,get} from '../../api/client'
import {Button,ErrorInfo,Input,Panel} from '../../components/ui/primitives'
import {contestCatalogKey,type Contest} from './context'

export function ContestYaml({contest}:{contest?:Contest}){
 const client=useQueryClient(),input=useRef<HTMLInputElement>(null)
 const [file,setFile]=useState<File>()
 const receive=useMutation({
  mutationFn:async(file:File)=>get(await api.POST('/api/contests/contest.yaml',{
   body:await file.text(),bodySerializer:value=>value,headers:{'Content-Type':'application/yaml'},
  })),
  onSuccess:()=>{
   setFile(undefined)
   if(input.current)input.current.value=''
   return client.invalidateQueries({queryKey:contestCatalogKey})
  },
 })
 const send=useMutation({mutationFn:async(id:string)=>{
  const yaml=get(await api.GET('/api/contests/{id}/contest.yaml',{params:{path:{id}},parseAs:'text'}))
  const url=URL.createObjectURL(new Blob([yaml],{type:'application/yaml'})),link=document.createElement('a')
  link.href=url;link.download='contest.yaml';link.click()
  setTimeout(()=>URL.revokeObjectURL(url),1000)
 }})
 return <Panel title="赛事配置 YAML">
  <ErrorInfo error={receive.error||send.error}/>
  <form className="form-row" onSubmit={e=>{e.preventDefault();if(file)receive.mutate(file)}}>
   <label>赛事配置文件<Input ref={input} type="file" accept=".yaml,.yml,application/yaml,text/yaml" required disabled={receive.isPending} onChange={e=>{setFile(e.target.files?.[0]);receive.reset()}}/></label>
   <Button disabled={!file||receive.isPending}>导入 YAML</Button>
   <Button type="button" disabled={!contest||send.isPending} onClick={()=>{if(contest)send.mutate(contest.id)}}>导出 YAML</Button>
  </form>
  {contest&&<p className="muted">导出赛事：{contest.name}</p>}
  <p className="muted">导入使用文件中的外部 ID 创建新赛事。</p>
  {receive.data&&<p role="status">已导入赛事：{receive.data.name}（{receive.data.external_id}）。</p>}
 </Panel>
}
