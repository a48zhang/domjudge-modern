import {useQuery} from '@tanstack/react-query'
import {api,get,type RecordData} from '../../api/client'
type SubmissionFilter={contest_id?:string;problem_id?:string;team_id?:string;language_id?:string}
export const useSubmissions=(query?:SubmissionFilter)=>useQuery({queryKey:['judging','submissions',query],queryFn:async()=>get(await api.GET('/api/judging/submissions',{params:{query}}))})
export const useHosts=()=>useQuery({queryKey:['judging','hosts'],queryFn:async()=>get(await api.GET('/api/judging/hosts'))})
export const useInternalErrors=()=>useQuery({queryKey:['judging','errors'],queryFn:async()=>get(await api.GET('/api/judging/errors'))})
export const records=(v:unknown):RecordData[]=>Array.isArray(v)?v.filter(x=>typeof x==='object'&&x!==null):[]
export const record=(v:unknown):RecordData=>typeof v==='object'&&v!==null&&!Array.isArray(v)?v as RecordData:{}
