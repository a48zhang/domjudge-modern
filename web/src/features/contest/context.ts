import {createContext,useContext,useEffect} from 'react'
import {useQuery,useQueryClient} from '@tanstack/react-query'
import {api,get} from '../../api/client'
import type {components} from '../../api/schema'
import {useMe} from '../identity'
import {contestProblemsKey} from './problem-catalog'

export type Contest=components['schemas']['ContestDto']
export const ContestContext=createContext<Contest|undefined>(undefined)
export const useContest=()=>useContext(ContestContext)
export const contestCatalogKey=['contests','catalog'] as const
export function useContests(publicOnly=false){
 const me=useMe()
 return useQuery({queryKey:[...contestCatalogKey,me.data?.user_id??null,publicOnly],enabled:me.isSuccess,
  queryFn:async({signal})=>get(await api.GET('/api/contests',{params:{query:{public_only:publicOnly||undefined}},signal}))})
}

// The schedule only wakes the current queries. The server owns admission.
export function useContestSchedule(contest:Contest|undefined,audience:string|null,publicOnly:boolean){
 const client=useQueryClient()
 const id=contest?.id,start=contest?.start_time_enabled?contest.start_time:null
 const end=contest?.start_time_enabled?contest.end_time:null
 useEffect(()=>{
  if(!id)return
  const catalog=[...contestCatalogKey,audience,publicOnly]
  function at(timestamp:string|null|undefined,run:()=>void){
   const deadline=timestamp?Date.parse(timestamp):NaN
   if(!(deadline>Date.now()))return
   let timer:ReturnType<typeof setTimeout>
   const schedule=()=>{
    const delay=deadline-Date.now()
    if(delay<=0)run()
    else timer=setTimeout(schedule,Math.min(delay,2_147_483_647))
   }
   schedule()
   return ()=>clearTimeout(timer)
  }
  const cancelStart=at(start,()=>{
   void client.invalidateQueries({queryKey:catalog,exact:true})
   void client.invalidateQueries({queryKey:contestProblemsKey(id)})
  })
  const cancelEnd=end!==start?at(end,()=>{void client.invalidateQueries({queryKey:catalog,exact:true})}):undefined
  return ()=>{cancelStart?.();cancelEnd?.()}
 },[id,start,end,audience,publicOnly,client])
}

// Layout and the scoreboard share the active selection so HTTP and SSE use
// the same category key while keeping a single event connection per screen.
type ScoreboardSelection={
 category:string
 teamAudience?:string
 publicPreview:boolean
 setCategory:(category:string)=>void
 setPreview:(publicPreview:boolean)=>void
}
export const ScoreboardSelectionContext=createContext<ScoreboardSelection|undefined>(undefined)
