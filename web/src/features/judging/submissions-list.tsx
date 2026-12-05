import {useEffect,useMemo,useRef,useState} from 'react'
import {Link} from '@tanstack/react-router'
import {useInfiniteQuery,useQuery,useQueryClient,type InfiniteData} from '@tanstack/react-query'
import {useVirtualizer} from '@tanstack/react-virtual'
import type {components,paths} from '../../api/schema'
import {api,get,raw,str,type RecordData} from '../../api/client'
import {Button,Empty,ErrorInfo} from '../../components/ui/primitives'
import {useContest} from '../contest'
import {useLanguages} from '../problems'
import {useSubmissions} from './queries'
import {VerdictBadge} from './verdict'

const PAGE_SIZE=50
type Verdict=components['schemas']['Verdict']
type Status=components['schemas']['SubmissionPageStatus']
type Query=NonNullable<paths['/api/judging/submissions/page']['get']['parameters']['query']>
type Filters=Omit<Query,'contest_id'|'cursor'|'limit'>
type Page=components['schemas']['Page']
const verdicts:Verdict[]=['AC','WA','TLE','MLE','OLE','RTE','CE','JE']
const statuses:Record<Status,string>={pending:'等待',running:'运行中',done:'已结束',cancelled:'已取消'}

type Names={problems:Map<string,string>;teams:Map<string,string>;languages:Map<string,string>}
function SubmissionTable({rows,jury=false,names,onNearEnd}:{rows:RecordData[];jury?:boolean;names?:Names;onNearEnd?:()=>void}){
 const viewport=useRef<HTMLDivElement>(null)
 const scrolling=useVirtualizer({count:rows.length,getScrollElement:()=>viewport.current,getItemKey:index=>str(rows[index]?.id??index),estimateSize:()=>42,overscan:8,scrollMargin:36})
 const visible=scrolling.getVirtualItems()
 const lastIndex=visible.at(-1)?.index??-1
 useEffect(()=>{if(lastIndex>=0&&lastIndex>=rows.length-6)onNearEnd?.()},[lastIndex,rows.length,onNearEnd])
 const top=visible.length?Math.max(0,visible[0].start-36):0
 const bottom=visible.length?Math.max(0,scrolling.getTotalSize()-(visible.at(-1)!.end-36)):0
 const shown=visible.length?visible.map(x=>[x.index,rows[x.index]] as const):rows.slice(0,20).map((row,i)=>[i,row] as const)
 const columns=jury?7:5
 return <div className="table-wrap" ref={viewport} style={{maxHeight:'60vh'}}><table aria-label={jury?'裁判提交列表':'队伍提交列表'}><thead><tr><th>提交</th><th>题目</th>{jury&&<th>队伍</th>}<th>语言</th><th>判定</th>{jury&&<th>有效</th>}<th>时间</th></tr></thead>
 <tbody>{top>0&&<tr aria-hidden="true"><td colSpan={columns} style={{height:top,padding:0,border:0}}/></tr>}{shown.map(([index,x])=><tr key={str(x.id)} aria-rowindex={index+2}><td><Link title={str(x.id)} to={jury?'/jury/submissions/$id':'/team/submissions/$id'} params={{id:str(x.id)}} search={jury?{judging_id:undefined}:undefined}>{str(x.id).slice(0,8)}</Link></td><td>{str(x.problem_name??names?.problems.get(str(x.problem_id))??x.problem_id)}</td>{jury&&<td>{str(x.team_name??names?.teams.get(str(x.team_id))??x.team_id)}</td>}<td>{str(x.language_name??names?.languages.get(str(x.language_id))??x.language_id)}</td><td><VerdictBadge late={!jury&&x.late===true} verdict={!jury&&x.late===true?x.verdict:x.verdict??x.status}/></td>{jury&&<td>{x.valid===true?'有效':'已忽略'}</td>}<td>{str(x.created_at)}</td></tr>)}{bottom>0&&<tr aria-hidden="true"><td colSpan={columns} style={{height:bottom,padding:0,border:0}}/></tr>}</tbody></table></div>
}
function TeamSubmissions({embedded}:{embedded:boolean}){
 const contest=useContest()
 const q=useSubmissions({contest_id:contest?.id})
 return <><h1>{embedded?'本队提交':'提交列表'}</h1><ErrorInfo error={q.error}/>{q.data&&<SubmissionTable rows={q.data}/>}
 {q.isSuccess&&!q.data.length&&<Empty/>}</>
}

function JurySubmissions({contestId}:{contestId?:string}){
 const [filters,setFilters]=useState<Filters>({})
 const [generation,setGeneration]=useState(0)
 const problemChoices=useQuery({queryKey:['contests',contestId,'problems'],enabled:!!contestId,
  queryFn:()=>raw<{problem_id:string;short_name:string}[]>(`/api/contests/${contestId}/problems`)})
 const teamChoices=useQuery({queryKey:['contests',contestId,'teams'],enabled:!!contestId,
  queryFn:()=>raw<{id:string;name:string}[]>(`/api/contests/${contestId}/teams`)})
 const languageChoices=useLanguages()
 const set=<K extends keyof Filters>(key:K,value:Filters[K])=>{
  setFilters(current=>({...current,[key]:value}))
 }
 const names:Names={
  problems:new Map(problemChoices.data?.map(p=>[p.problem_id,p.short_name])),
  teams:new Map(teamChoices.data?.map(p=>[p.id,p.name])),
  languages:new Map(languageChoices.data?.map(p=>[p.id,p.name])),
 }
 return <><h1>提交列表</h1><ErrorInfo error={problemChoices.error||teamChoices.error||languageChoices.error}/>
 <div className="toolbar">
 <label>题目<select value={filters.problem_id??''} onChange={e=>set('problem_id',e.target.value||undefined)}><option value="">全部题目</option>{problemChoices.data?.map(x=><option key={x.problem_id} value={x.problem_id}>{x.short_name}</option>)}</select></label>
 <label>队伍<select value={filters.team_id??''} onChange={e=>set('team_id',e.target.value||undefined)}><option value="">全部队伍</option>{teamChoices.data?.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select></label>
 <label>语言<select value={filters.language_id??''} onChange={e=>set('language_id',e.target.value||undefined)}><option value="">全部语言</option>{languageChoices.data?.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select></label>
 <label>判定<select value={filters.verdict??''} onChange={e=>set('verdict',(e.target.value||undefined) as Verdict|undefined)}><option value="">全部判定</option>{verdicts.map(x=><option key={x}>{x}</option>)}</select></label>
 <label>有效状态<select value={filters.valid===undefined?'':String(filters.valid)} onChange={e=>set('valid',e.target.value===''?undefined:e.target.value==='true')}><option value="">全部</option><option value="true">有效</option><option value="false">已忽略</option></select></label>
 <label>评测状态<select value={filters.status??''} onChange={e=>set('status',(e.target.value||undefined) as Status|undefined)}><option value="">全部状态</option>{Object.entries(statuses).map(([value,name])=><option key={value} value={value}>{name}</option>)}</select></label>
 </div>
 <JurySubmissionHistory key={JSON.stringify([filters,generation])} contestId={contestId} filters={filters} names={names} generation={generation} refresh={()=>setGeneration(generation+1)}/>
 </>
}

function fetchSubmissionPage(contestId:string|undefined,filters:Filters,cursor:string|undefined,signal:AbortSignal){
 const query:Query={...filters,contest_id:contestId,cursor,limit:PAGE_SIZE}
 return api.GET('/api/judging/submissions/page',{params:{query},signal}).then(get)
}

function JurySubmissionHistory({contestId,filters,names,generation,refresh}:{contestId?:string;filters:Filters;names:Names;generation:number;refresh:()=>void}){
 // Contest SSE patches loaded rows; new submissions refresh only the live head.
 const client=useQueryClient()
 const historyKey=['judging','submission-history',contestId,filters,generation]
 const history=useInfiniteQuery({
  queryKey:historyKey,
  initialPageParam:undefined as string|undefined,
  queryFn:({pageParam,signal})=>fetchSubmissionPage(contestId,filters,pageParam,signal),
  getNextPageParam:page=>page.next_cursor??undefined,
  staleTime:'static',
  gcTime:0,
 })
 const firstPage=history.data?.pages[0]
 return <>
  <div className="toolbar"><Button type="button" onClick={refresh} disabled={history.isPending}>刷新提交列表</Button></div>
  <ErrorInfo error={history.error}/>
  {history.isPending&&<p role="status">加载提交…</p>}
  {firstPage&&history.data&&<JurySubmissionRows contestId={contestId} filters={filters} names={names} generation={generation} pages={history.data.pages}
   hasNext={history.hasNextPage} fetching={history.isFetchingNextPage} nextFailed={history.isFetchNextPageError} next={()=>history.fetchNextPage()}
   adoptHead={firstPage.next_cursor?undefined:page=>client.setQueryData<InfiniteData<Page>>(historyKey,current=>current&&{...current,pages:[page]})}/>}
 </>
}

function mergeSubmissionPages(pages:Page[],head:Page){
 if(!head.next_cursor)return head.items
 const merged=new Map(head.items.map(item=>[item.id,item]))
 const first=pages[0].items
 // Any anchored row older than our overlap can have simply moved past the current head window.
 let lastOverlap=first.length-1
 while(lastOverlap>=0&&!merged.has(first[lastOverlap].id))lastOverlap--
 for(const row of first.slice(lastOverlap+1))if(!merged.has(row.id))merged.set(row.id,row)
 for(const page of pages.slice(1))for(const row of page.items)if(!merged.has(row.id))merged.set(row.id,row)
 return [...merged.values()]
}

function JurySubmissionRows({contestId,filters,names,generation,pages,hasNext,fetching,nextFailed,next,adoptHead}:{contestId?:string;filters:Filters;names:Names;generation:number;pages:Page[];hasNext:boolean;fetching:boolean;nextFailed:boolean;next:()=>void;adoptHead?:(page:Page)=>void}){
 const head=useQuery({
  queryKey:['judging','submissions','head',contestId,filters,generation],
  queryFn:({signal})=>fetchSubmissionPage(contestId,filters,undefined,signal),
  initialData:pages[0],
  staleTime:Infinity,
  gcTime:0,
 })
 useEffect(()=>{if(head.data.next_cursor)adoptHead?.(head.data)},[adoptHead,head.data])
 // Leave the loaded pages and their cursor anchors intact when a changed row leaves a filter.
 const rows=useMemo(()=>mergeSubmissionPages(pages,head.data).filter(row=>
  (filters.verdict===undefined||row.verdict===filters.verdict)&&
  (filters.status===undefined||row.status===filters.status)&&
  (filters.valid===undefined||row.valid===filters.valid)),[pages,head.data,filters])
 const more=hasNext&&!!head.data.next_cursor
 return <>
  <ErrorInfo error={head.error}/>
  <p role="status">{fetching?'正在加载较早的提交…':`已加载 ${rows.length} 条提交${more?'':'，已到末尾'}`}</p>
  {!rows.length?<Empty label="当前筛选没有提交。"/>:
   <SubmissionTable rows={rows} jury names={names} onNearEnd={more&&!fetching&&!nextFailed?next:undefined}/>}
  {nextFailed&&<Button type="button" onClick={next}>重试加载较早的提交</Button>}
 </>
}
export function Submissions({jury=false,embedded=false}:{jury?:boolean;embedded?:boolean}){
 const contest=useContest()
 return jury?<JurySubmissions key={contest?.id??'all'} contestId={contest?.id}/>:<TeamSubmissions embedded={embedded}/>
}
