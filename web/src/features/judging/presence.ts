import {useEffect,useReducer} from 'react'
import type {RecordData} from '../../api/client'

// DOMjudge 9.0.2: judgehost_warning / judgehost_critical.
const WARNING_MS=30_000
const CRITICAL_MS=120_000

export const hostPresenceLabels={
 online:'在线',warning:'心跳延迟',offline:'离线',unconnected:'未连接',disabled:'停用',
}
type Presence=keyof typeof hostPresenceLabels

export function useJudgehostPresence(hosts?:RecordData[]){
 const [tick,recheck]=useReducer((n:number)=>n+1,0)
 const now=Date.now()
 let deadline=Infinity
 const statuses=hosts?.map((host):Presence=>{
  if(host.enabled!==true)return 'disabled'
  const heartbeat=typeof host.last_heartbeat==='string'?Date.parse(host.last_heartbeat):NaN
  if(!Number.isFinite(heartbeat))return 'unconnected'
  if(now>=heartbeat+CRITICAL_MS)return 'offline'
  if(now>=heartbeat+WARNING_MS){
   deadline=Math.min(deadline,heartbeat+CRITICAL_MS)
   return 'warning'
  }
  deadline=Math.min(deadline,heartbeat+WARNING_MS)
  return 'online'
 })
 useEffect(()=>{
  if(deadline===Infinity)return
  const timer=setTimeout(recheck,Math.max(0,deadline-Date.now()))
  return ()=>clearTimeout(timer)
 },[deadline,tick])
 return statuses
}
