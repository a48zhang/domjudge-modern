import {useEffect,useRef,useState} from 'react'
import {type InfiniteData,type QueryKey,useQueryClient} from '@tanstack/react-query'
import type {components} from '../../api/schema'
import {readEventStream} from '../../api/events'
import {endpoint,token,type RecordData} from '../../api/client'
import {contestCatalogKey} from './context'
import {contestProblemsKey} from './problem-catalog'
import {boardQueryKey,normalizeTeamOverlay,teamBoardQueryKey} from './scoreboard'
import {applyScoreboardPatch} from './scoreboard-patch'
import {applyTeamScoreboardUpdate,type TeamScoreboardState} from './team-scoreboard-patch'

type FeedState='idle'|'connecting'|'connected'|'disconnected'
type View=components['schemas']['UiView']
type Notification=components['schemas']['UpdateFrame']
type WireTeamUpdate=components['schemas']['TeamScoreboardUpdate']
type BoardUpdate=components['schemas']['ScoreboardUpdate']
type BoardCache={board:components['schemas']['Board'];version:string|null}
const nextBoardVersion=(update:BoardUpdate)=>update.kind==='reset'?update.version:update.patch.next
type Balloon=components['schemas']['BalloonDto']
type BalloonFrame=Pick<Notification,'balloon_deliveries'|'balloon_upserts'|'balloon_first_solves'>
type BalloonPatches={
 rows:Map<string,Balloon>;
 deliveries:Map<string,string>;
 winners:Map<string,string|null>;
}
const balloonPatches=():BalloonPatches=>({rows:new Map(),deliveries:new Map(),winners:new Map()})
function mergeBalloonPatches(patches:BalloonPatches,frame:BalloonFrame){
 for(const row of frame.balloon_upserts??[])patches.rows.set(row.id,row)
 for(const {id,delivered_at} of frame.balloon_deliveries??[])patches.deliveries.set(id,delivered_at)
 for(const {problem_id,team_id} of frame.balloon_first_solves??[])patches.winners.set(problem_id,team_id)
}
type SubmissionChange=NonNullable<Notification['submission_changes']>[number]
type SubmissionPage=components['schemas']['Page']

function patchSubmissionPage(page:SubmissionPage,updates:Map<string,SubmissionChange>){
 let changed=false
 const items=page.items.map(row=>{
  const patch=updates.get(row.id)
  if(!patch||(row.active_judging_id===patch.active_judging_id&&row.valid===patch.valid
      &&row.verdict===patch.verdict&&row.score===patch.score&&row.status===patch.status))return row
  changed=true
  return {...row,...patch}
 })
 return changed?{...page,items}:page
}

function timestampFraction(time:string){
 const fraction=/\.(\d+)(?:Z|[+-]\d{2}:\d{2})$/.exec(time)?.[1]??''
 return Number(fraction.padEnd(6,'0').slice(3,6))
}
function balloonOrder(a:Balloon,b:Balloon){
 const left=a.delivered_at,right=b.delivered_at
 if(!left&&right)return -1
 if(left&&!right)return 1
 if(left&&right){
  const order=Date.parse(left)-Date.parse(right)||timestampFraction(left)-timestampFraction(right)
  if(order)return order
 }
 return a.id===b.id?0:a.id<b.id?-1:1
}

export function useContestUpdates(id:string|undefined,view:View|undefined,audience?:string|null,scoreboard=false,category=''){
 const client=useQueryClient()
 const [state,setState]=useState<FeedState>('idle')
 const resume=useRef<{scope:string;cursor?:string}>(undefined)
 useEffect(()=>{
  if(!view||!id){setState('idle');return}
  const credential=token.get()
  const abort=new AbortController()
  const scope=JSON.stringify([id,view,audience])
  if(resume.current?.scope!==scope)resume.current={scope}
  const streamCursor=resume.current
  let delay=1000,timeout:ReturnType<typeof setTimeout>|undefined,flushTimer:ReturnType<typeof setTimeout>|undefined
  const keys=new Map<string,{queryKey:QueryKey;exact?:boolean;predicate?:(query:{queryKey:QueryKey})=>boolean}>()
  const boardKey=scoreboard&&(view==='public'||view==='jury')?boardQueryKey(id,view,category):undefined
  const teamKey=scoreboard&&view==='team'&&audience?teamBoardQueryKey(id,audience,category):undefined
  const subscribedKey=teamKey??boardKey
  const cache=client.getQueryCache()
  const isBoardKey=(key:QueryKey)=>!!subscribedKey&&subscribedKey.length===key.length&&subscribedKey.every((part,i)=>part===key[i])
  let incremental=false,pendingBoard:BoardUpdate[]=[],lastRefreshVersion:string|undefined
  function drainBoard(){
   if(!boardKey||!pendingBoard.length)return
   const query=cache.find({queryKey:boardKey,exact:true})
   if(query?.state.fetchStatus==='fetching')return
   if(!query){pendingBoard=[];return}
   const updates=pendingBoard
   pendingBoard=[]
   const current=client.getQueryData<BoardCache>(boardKey)
   let currentBoard=current?.board,version=current?.version
   // A completed GET may already contain an event in the queued batch.
   let first=0
   for(let i=updates.length-1;i>=0;i--){
    if(nextBoardVersion(updates[i])===version){first=i+1;break}
   }
   let gap=false
   for(const update of updates.slice(first)){
    if(update.kind==='reset'||!currentBoard||!version){gap=true;break}
    const result=applyScoreboardPatch({board:currentBoard,version},{...update.patch,placement:update.patch.placement??undefined})
    if(result.kind==='refresh'){gap=true;break}
    currentBoard=result.state.board
    version=result.state.version
   }
   if(gap){
    const target=nextBoardVersion(updates.at(-1)!)
    if(lastRefreshVersion!==target){
     lastRefreshVersion=target
     void client.invalidateQueries({queryKey:boardKey,exact:true},{cancelRefetch:false})
    }
   }else if(currentBoard&&version&&version!==current?.version){
    client.setQueryData<BoardCache>(boardKey,{board:currentBoard,version})
   }
  }
  let pendingTeam:WireTeamUpdate[]=[],lastTeamRefresh:string|undefined
  const teamPair=(baseline:string,overlay?:string|null)=>JSON.stringify([baseline,overlay??null])
  function drainTeam(){
   if(!teamKey||!pendingTeam.length)return
   const query=cache.find({queryKey:teamKey,exact:true})
   if(query?.state.fetchStatus==='fetching')return
   const updates=pendingTeam
   pendingTeam=[]
   if(!query)return
   const current=client.getQueryData<TeamScoreboardState>(teamKey)
   let next=current,first=0
   // The snapshot may already include part of a queued batch.
   for(let i=updates.length-1;current&&i>=0;i--){
    if(updates[i].baseline_version===current.baseline.version&&updates[i].overlay_version===current.overlay_version){
     first=i+1;break
    }
   }
   for(const update of updates.slice(first)){
    if(!next||update.kind==='reset'){next=undefined;break}
    const result=applyTeamScoreboardUpdate(next,{...update,overlay:normalizeTeamOverlay(update.overlay)})
    if(result.kind==='refresh'){next=undefined;break}
    next=result.state
   }
   if(!next){
    const latest=updates.at(-1)!
    const target=teamPair(latest.baseline_version,latest.overlay_version)
    if(lastTeamRefresh!==target){
     lastTeamRefresh=target
     void client.invalidateQueries({queryKey:teamKey,exact:true},{cancelRefetch:false})
    }
   }else if(next!==current){
    client.setQueryData<TeamScoreboardState>(teamKey,next)
   }
  }
  function invalidateScoreboards(){
   const queryKey=['contests',id,'scoreboard']
   keys.set(JSON.stringify(queryKey),{queryKey,predicate:incremental?query=>!isBoardKey(query.queryKey):undefined})
  }
  const problemKey=contestProblemsKey(id)
  const balloonKey=['contests',id,'balloons']
  let pendingBalloons:BalloonPatches|undefined
  const pendingSubmissions=new Map<string,Map<string,SubmissionChange>>()
  function applySubmissionChanges(key:QueryKey,updates:Map<string,SubmissionChange>){
   if(key[1]==='submission-history'){
    client.setQueryData<InfiniteData<SubmissionPage>>(key,current=>{
     if(!current)return current
     const pages=current.pages.map(page=>patchSubmissionPage(page,updates))
     return pages.some((page,index)=>page!==current.pages[index])?{...current,pages}:current
    })
   }else{
    client.setQueryData<SubmissionPage>(key,current=>current&&patchSubmissionPage(current,updates))
   }
  }
  function receiveSubmissionChanges(changes:SubmissionChange[]){
   const updates=new Map(changes.map(change=>[change.id,change]))
   const queries=[
    ...cache.findAll({queryKey:['judging','submission-history',id]}),
    ...cache.findAll({queryKey:['judging','submissions','head',id]}),
   ]
   for(const query of queries){
    if(query.state.fetchStatus==='fetching'){
     const pending=pendingSubmissions.get(query.queryHash)??new Map<string,SubmissionChange>()
     for(const [id,patch] of updates)pending.set(id,patch)
     pendingSubmissions.set(query.queryHash,pending)
    }
    applySubmissionChanges(query.queryKey,updates)
   }
   for(const {id} of changes)mark(['judging','submission',id])
  }
  function applyBalloons(updates:BalloonPatches){
   client.setQueryData<Balloon[]>(balloonKey,current=>{
    if(!current)return current
    const rows=new Map(current.map(row=>[row.id,row]))
    for(const [id,incoming] of updates.rows){
     const existing=rows.get(id)
     if(!existing)rows.set(id,incoming)
    }
    let changed=rows.size!==current.length
    for(const [id,row] of rows){
     const delivered_at=row.delivered_at??updates.deliveries.get(id)??null
     const first_to_solve=updates.winners.has(row.problem_id)
      ?updates.winners.get(row.problem_id)===row.team_id:row.first_to_solve
     if(delivered_at===row.delivered_at&&first_to_solve===row.first_to_solve)continue
     rows.set(id,{...row,delivered_at,first_to_solve})
     changed=true
    }
    return changed?[...rows.values()].sort(balloonOrder):current
   })
  }
  function receiveBalloons(frame:BalloonFrame){
   if(client.getQueryState(balloonKey)?.fetchStatus==='fetching'){
    pendingBalloons??=balloonPatches()
    mergeBalloonPatches(pendingBalloons,frame)
   }
   const updates=balloonPatches()
   mergeBalloonPatches(updates,frame)
   applyBalloons(updates)
  }
  const unsubscribe=client.getQueryCache().subscribe(event=>{
   if(event.type==='removed'){pendingSubmissions.delete(event.query.queryHash);return}
   if(event.type!=='updated'||event.query.state.fetchStatus!=='idle')return
   if(isBoardKey(event.query.queryKey)){
    if(teamKey)drainTeam()
    else drainBoard()
   }
   const submissions=pendingSubmissions.get(event.query.queryHash)
   if(submissions){
    pendingSubmissions.delete(event.query.queryHash)
    applySubmissionChanges(event.query.queryKey,submissions)
   }
   if(!pendingBalloons||event.query!==client.getQueryCache().find({queryKey:balloonKey,exact:true}))return
   const updates=pendingBalloons
   pendingBalloons=undefined
   applyBalloons(updates)
  })
  function mark(queryKey:QueryKey,exact=false){keys.set(JSON.stringify(queryKey),{queryKey,exact})}
  function receive(event:Notification){
   streamCursor.cursor=event.token??streamCursor.cursor
   if(subscribedKey&&event.scoreboard_incremental===true)incremental=true
   if(incremental&&boardKey&&event.scoreboard_updates?.length){
    pendingBoard.push(...event.scoreboard_updates)
    drainBoard()
   }
   if(incremental&&teamKey&&event.team_scoreboard_update){
    pendingTeam.push(event.team_scoreboard_update)
    drainTeam()
   }
   if(event.heartbeats?.length){
    const updates=new Map(event.heartbeats.map(host=>[host.id,host]))
    client.setQueryData<RecordData[]>(['judging','hosts'],current=>{
     if(!current)return current
     let changed=false
     const hosts=current.map(host=>{
      const update=typeof host.id==='string'?updates.get(host.id):undefined
      if(!update)return host
      const time=update.last_heartbeat,active=update.active_slots??host.active_slots
      if(time===host.last_heartbeat&&active===host.active_slots)return host
      // Resume frames may predate a newer host snapshot already in the cache.
      if(typeof host.last_heartbeat==='string'&&Date.parse(time)<Date.parse(host.last_heartbeat))return host
      changed=true
      return {...host,last_heartbeat:time,active_slots:active}
     })
     return changed?hosts:current
    })
   }
   if(event.balloon_deliveries?.length||event.balloon_upserts?.length||event.balloon_first_solves?.length)receiveBalloons(event)
   if(view==='jury'&&event.submission_changes?.length)receiveSubmissionChanges(event.submission_changes)
   for(const section of event.sections)switch(section){
    case 'contest':mark(contestCatalogKey);break
    case 'scoreboard':invalidateScoreboards();break
    case 'submissions':mark(['judging','submissions']);mark(['judging','submission']);break
    case 'clarifications':mark(['contests',id,'clarifications']);break
    case 'judgehosts':mark(['judging','hosts']);mark(['judging','errors']);break
    case 'rejudgings':mark(['judging','rejudgings']);break
    case 'balloons':{
     const snapshot=client.getQueryState(balloonKey)
     if(event.token||(snapshot?.data!==undefined&&snapshot.fetchStatus!=='fetching'))mark(balloonKey,true)
     break
    }
    case 'prints':mark(['contests',id,'print-jobs']);break
    case 'problems':mark(['problems']);mark(problemKey);invalidateScoreboards();break
   }
   if(keys.size&&!flushTimer)flushTimer=setTimeout(()=>{
    flushTimer=undefined
    for(const filter of keys.values())void client.invalidateQueries(filter)
    keys.clear()
   },150)
  }
  async function listen(){
   setState('connecting')
   const query=new URLSearchParams({view:view!})
   if(streamCursor.cursor)query.set('since_token',streamCursor.cursor)
   incremental=false
   if(teamKey){
    const current=client.getQueryData<TeamScoreboardState>(teamKey)
    query.set('scoreboard_version',current?.baseline.version??'')
    query.set('team_overlay_version',current?.overlay_version??'')
   }else if(boardKey){
    query.set('scoreboard_version',client.getQueryData<BoardCache>(boardKey)?.version??'')
   }
   if((teamKey||boardKey)&&category)query.set('scoreboard_category',category)
   const path=endpoint+'/api/contests/'+encodeURIComponent(id!)+'/updates?'+query
   const headers=new Headers({Accept:'text/event-stream'})
   if(credential)headers.set('Authorization',`Bearer ${credential}`)
   try{
    const r=await fetch(path,{signal:abort.signal,headers})
    if(abort.signal.aborted)return
    if(!r.ok||!r.body||!r.headers.get('content-type')?.includes('text/event-stream')){
     if(r.status===401||r.status===403||r.status===404){setState('disconnected');return}
     throw Error('event stream unavailable')
    }
    setState('connected');delay=1000
    await readEventStream(r,({kind,id,data})=>{
     if(!abort.signal.aborted&&kind==='update'){const event=JSON.parse(data) as Notification;receive({...event,token:event.token??id})}
    })
   }catch{
    if(abort.signal.aborted)return
   }
   if(!abort.signal.aborted){setState('disconnected');timeout=setTimeout(()=>void listen(),delay);delay=Math.min(delay*2,15000)}
  }
  void listen()
  return()=>{abort.abort();unsubscribe();clearTimeout(timeout);clearTimeout(flushTimer)}
 },[id,view,audience,scoreboard,category,client])
 return state
}
