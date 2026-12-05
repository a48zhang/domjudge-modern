import {useMutation,useQuery,useQueryClient} from '@tanstack/react-query'
import {api,get} from '../../api/client'
import type {components} from '../../api/schema'
import {ErrorInfo,Panel} from '../../components/ui/primitives'

type Detail=components['schemas']['SubmissionDetail']
export function SampleDetailsSettings({contestId}:{contestId:string}){
 const client=useQueryClient()
 const key=['judging','sample-details',contestId]
 const path='/api/judging/contests/{contest_id}/sample-details'
 const params={path:{contest_id:contestId}}
 const q=useQuery({queryKey:key,queryFn:async()=>get(await api.GET(path,{params}))})
 const save=useMutation({
  mutationFn:async(body:{team_sample_details:boolean}|{team_show_late_result:boolean})=>get(await api.PUT(path,{params,body})),
  onSuccess:async data=>{
   client.setQueryData(key,data)
   await Promise.all([client.invalidateQueries({queryKey:['judging','submission'],predicate:q=>(q.state.data as Detail|undefined)?.contest_id===contestId}),
    client.invalidateQueries({queryKey:['judging','submissions']})])
  },
 })
 return <Panel title="选手判定显示">
  <ErrorInfo error={q.error||save.error}/>
  {q.isPending&&<p role="status">加载样例可见设置…</p>}
  {q.data&&<div className="stack"><label className="flex items-center">
   <input type="checkbox" disabled={save.isPending} checked={q.data.team_sample_details}
    onChange={e=>save.mutate({team_sample_details:e.target.checked})}/>
   允许选手查看本队提交的样例判定、CPU 与墙钟用时
  </label><label className="flex items-center">
   <input type="checkbox" disabled={save.isPending} checked={q.data.team_show_late_result}
    onChange={e=>save.mutate({team_show_late_result:e.target.checked})}/>
   向选手显示迟交的评测结果
  </label></div>}
 </Panel>
}
