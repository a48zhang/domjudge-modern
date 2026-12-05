import {useQuery} from '@tanstack/react-query'
import {api,get} from '../../api/client'

export const contestProblemsKey=(id:string)=>['contests',id,'problem-catalog'] as const

export function useContestProblems(id:string,publicOnly=false,enabled=true){
 const key=contestProblemsKey(id)
 return useQuery({queryKey:publicOnly?[...key,'public']:key,enabled:!!id&&enabled,
  queryFn:async({signal})=>{
   const response=await api.GET('/api/contests/{id}/problems',{params:{path:{id},query:{public_only:publicOnly||undefined}},signal})
   return publicOnly&&response.response.status===404?[]:get(response)
  }})
}
