import {useQuery} from '@tanstack/react-query'
import {api,get} from '../../api/client'

export class ContestCatalogUnavailable extends Error {}

export const contestProblemsKey=(id:string)=>['contests',id,'problem-catalog'] as const

export function useContestProblems(id:string,publicOnly=false,enabled=true){
 const key=contestProblemsKey(id)
 return useQuery({queryKey:publicOnly?[...key,'public']:key,enabled:!!id&&enabled,
  retry:(attempt,error)=>!(error instanceof ContestCatalogUnavailable)&&attempt<3,
  queryFn:async({signal})=>{
   const response=await api.GET('/api/contests/{id}/problems',{params:{path:{id},query:{public_only:publicOnly||undefined}},signal})
   if(response.response.status===404){
    if(publicOnly)return []
    throw new ContestCatalogUnavailable('比赛题目暂不可用。')
   }
   return get(response)
  }})
}
