import {useContext,useEffect,useRef,useState} from 'react'
import {useQuery} from '@tanstack/react-query'
import {useVirtualizer} from '@tanstack/react-virtual'
import {api,get} from '../../api/client'
import type {components} from '../../api/schema'
import {Empty,ErrorInfo,Panel} from '../../components/ui/primitives'
import {ScoreboardSelectionContext,useContest,type Contest} from './context'
import {cellPresentation} from './cell'
import {applyTeamOverlay,type TeamOverlay,type TeamScoreboardState} from './team-scoreboard-patch'

type Board=components['schemas']['Board']

export function ContestClock({contest}:{contest:Contest}) {
 const [now,setNow]=useState(Date.now)
 useEffect(()=>{const handle=setInterval(()=>setNow(Date.now()),1000);return()=>clearInterval(handle)},[])
 if(!contest.start_time_enabled||!contest.start_time)return <span className="clock">开赛待定</span>
 const start=Date.parse(contest.start_time)
 const freeze=contest.freeze_time ? Date.parse(contest.freeze_time) : null
 const end=contest.end_time ? Date.parse(contest.end_time) : null
 const phase=now<start?'距开赛': end!==null&&now>=end?'比赛结束':end!==null?'距结束':'比赛进行中'
 const remainingUntil=now<start?start:end!==null&&now<end?end:null
 const seconds=Math.max(0,Math.round(((remainingUntil??now)-now)/1000))
 const clock=[Math.floor(seconds/3600),Math.floor(seconds/60)%60,Math.floor(seconds)%60].map(x=>String(x).padStart(2,'0')).join(':')
 const progress=end!==null&&end>start?Math.min(100,Math.max(0,(now-start)/(end-start)*100)):null
 return <span className="clock">{phase}{remainingUntil!==null&&` ${clock}`}{freeze!==null&&now>=freeze&&!(contest.unfreeze_time&&Date.parse(contest.unfreeze_time)<=now)&&' · 封榜'}{progress!==null&&<progress className="ml-2 w-20" value={progress} max={100} aria-label="赛程进度"/>}</span>
}
export function ScoreboardGrid({board,label='比赛榜单'}:{board:Board;label?:string}) {
 const viewport=useRef<HTMLDivElement>(null)
 const virtual=useVirtualizer({count:board.rows.length,getScrollElement:()=>viewport.current,estimateSize:()=>38,overscan:10,scrollMargin:34})
 const virtualRows=virtual.getVirtualItems()
 const top=virtualRows.length?Math.max(0,virtualRows[0].start-34):0
 const bottom=virtualRows.length?Math.max(0,virtual.getTotalSize()-(virtualRows.at(-1)!.end-34)):0
 const rows=virtualRows.length?virtualRows.map(x=>[x.index,board.rows[x.index]] as const):board.rows.slice(0,20).map((x,i)=>[i,x] as const)
 const span=5+board.problems.length
 return <div ref={viewport} className="table-wrap" style={{maxHeight:'68vh'}}><table aria-label={label}><thead><tr><th>排名</th><th>队伍</th><th>解题</th><th>分数</th><th>罚时</th>{board.problems.map(p=><th key={p.id}>{p.label}</th>)}</tr></thead>
 <tbody>{top>0&&<tr aria-hidden="true"><td colSpan={span} style={{height:top,padding:0,border:0}}/></tr>}
 {rows.map(([i,r])=><tr key={r.team_id} aria-rowindex={i+2}><td>{r.rank}</td><td>{r.name}{r.unofficial?' *':''}{r.hidden&&<span className="ml-2 text-muted-foreground">隐藏</span>}</td><td>{r.solved_count}</td><td>{r.points}</td><td>{r.penalty}</td>{r.cells.map((c,j)=>{
  const status=cellPresentation(c)
  return <td key={board.problems[j]?.id??j}><span className={`status ${status.style}`}>{status.label}</span></td>
 })}</tr>)}
 {bottom>0&&<tr aria-hidden="true"><td colSpan={span} style={{height:bottom,padding:0,border:0}}/></tr>}</tbody></table></div>
}
type BoardView='public'|'jury'|'jury-preview'|'team'
export const boardQueryKey=(id:string,view:BoardView,category='',affiliation='')=>
 ['contests',id,'scoreboard',view,category,affiliation] as const
export const teamBoardQueryKey=(id:string,audience:string,category='')=>
 ['contests',id,'scoreboard','team-projection',audience,category] as const
export function normalizeTeamOverlay(overlay:components['schemas']['TeamOverlay']|null|undefined):TeamOverlay|null{
 return overlay?{...overlay,remove:overlay.remove??null,shift:overlay.shift??null}:null
}
type BoardCache={board:Board;version:string|null}
export function useBoard(id:string,view:BoardView,category='',affiliation=''){
 const teamAudience=useContext(ScoreboardSelectionContext)?.teamAudience
 const audience=view==='team'&&!affiliation?teamAudience:undefined
 return useQuery({queryKey:audience?teamBoardQueryKey(id,audience,category):boardQueryKey(id,view,category,affiliation),
  enabled:!!id,staleTime:audience?Infinity:0,queryFn:async({signal}):Promise<BoardCache|TeamScoreboardState>=>{
  if(audience){
   const params={path:{id},query:category?{category}:undefined}
   const {baseline,baseline_version,overlay,overlay_version}=get(await api.GET(
    '/api/contests/{id}/scoreboard/team/projection',{params,signal,cache:'no-store'}))
   return {baseline:{board:baseline,version:baseline_version},overlay_version,board:applyTeamOverlay(baseline,normalizeTeamOverlay(overlay))}
  }
  const params={path:{id},query:{category:category||undefined,affiliation:affiliation||undefined}}
  const previewParams={...params,query:{...params.query,public_preview:true}}
  const response=await(view==='jury-preview'?api.GET('/api/contests/{id}/scoreboard/jury',{params:previewParams,signal,cache:'no-store'}):
    view==='team'?api.GET('/api/contests/{id}/scoreboard/team',{params,signal}):
    view==='jury'?api.GET('/api/contests/{id}/scoreboard/jury',{params,signal,cache:'no-cache'}):
    api.GET('/api/contests/{id}/scoreboard',{params,signal,cache:'no-cache'}))
  return {board:get(response),version:response.response.headers.get('etag')}
 },select:value=>value.board})
}
export function Scoreboard({mode='public'}:{mode?:'public'|'jury'|'team'}) {
 const contest=useContest(),id=contest?.id||''
 const [localCategory,setLocalCategory]=useState(''),[affiliation,setAffiliation]=useState(''),[official,setOfficial]=useState(false),[showHidden,setShowHidden]=useState(true)
 const selection=useContext(ScoreboardSelectionContext)
 const category=selection?.category??localCategory
 const setCategory=selection?.setCategory??setLocalCategory
 const publicPreview=selection?.publicPreview??false
 const view=publicPreview?'jury-preview':mode
 const filters=useQuery({queryKey:['contests',id,'scoreboard-filters'],enabled:!!id,queryFn:async()=>get(await api.GET('/api/contests/{id}/scoreboard/filters',{params:{path:{id}}}))})
 // Affiliation selects rows after the server has ranked the chosen view.
 const filterAffiliationLocally=!!affiliation&&!publicPreview
 const q=useBoard(id,view,category,filterAffiliationLocally?'':affiliation)
 if(!id)return <Empty label="请选择比赛。"/>
 const board=q.data&&{...q.data,rows:q.data.rows.filter(x=>
  (!filterAffiliationLocally||x.affiliation_id===affiliation)&&(!official||!x.unofficial)&&(view!=='jury'||showHidden||!x.hidden))}
 return <><h1>{mode==='jury'?'裁判榜单':mode==='team'?'队伍榜单':'公开榜单'}</h1><div className="toolbar">
 <select value={category} onChange={e=>setCategory(e.target.value)} aria-label="分组"><option value="">全部分组</option>{filters.data?.categories.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select>
 <select value={affiliation} onChange={e=>setAffiliation(e.target.value)} aria-label="机构"><option value="">全部机构</option>{filters.data?.affiliations.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select>
 {mode==='jury'&&<label className="flex items-center"><input type="checkbox" checked={publicPreview} onChange={e=>selection?.setPreview(e.target.checked)}/>预览公榜</label>}
 {view==='jury'&&<label className="flex items-center"><input type="checkbox" checked={showHidden} onChange={e=>setShowHidden(e.target.checked)}/>显示隐藏队伍</label>}
 <label className="flex items-center"><input type="checkbox" checked={official} onChange={e=>setOfficial(e.target.checked)}/>只显示正式队伍</label>
 </div><ErrorInfo error={q.error||filters.error}/>{board&&<ScoreboardGrid board={board}/>}</>
}

export function TeamMiniScoreboard(){
 const id=useContest()?.id??''
 const q=useBoard(id,'team')
 if(!id)return null
 const board=q.data
 const own=board&&'own_team_id' in board?board.rows.find(row=>row.team_id===board.own_team_id):undefined
 return <Panel title="本队榜单">
  <ErrorInfo error={q.error}/>
  {q.isPending&&<p role="status">加载本队榜单…</p>}
  {own&&board&&<ScoreboardGrid board={{problems:board.problems,rows:[own]}} label="本队榜单"/>}
  {q.isSuccess&&!own&&<Empty label="本队暂未出现在榜单中。"/>}
 </Panel>
}
