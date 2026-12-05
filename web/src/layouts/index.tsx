import {useState} from 'react'
import {useQuery,useQueryClient} from '@tanstack/react-query'
import {Link,Outlet,useNavigate,useRouterState} from '@tanstack/react-router'
import {api,get,token} from '../api/client'
import {Button,Empty,ErrorInfo} from '../components/ui/primitives'
import {CapabilitiesContext,capabilitiesKey,useMe,useIdentitySettings} from '../features/identity'
import {ScoreboardSelectionContext,useContestSchedule} from '../features/contest/context'
import {useContestUpdates} from '../features/contest/live'
import {ContestClock,ContestContext,useContests} from '../features/contest'

export function Layout(){
 const path=useRouterState({select:s=>s.location.pathname})
 const publicProblems=path==='/public/problems'
 const m=useMe(),s=useIdentitySettings(!!m.data?.user_id),q=useContests(publicProblems),c=useQueryClient(),nav=useNavigate()
 const capabilities=useQuery({queryKey:capabilitiesKey,queryFn:async()=>get(await api.GET('/api/capabilities'))})
 const printing=capabilities.data?.printing===true
 const cds=capabilities.data?.cds===true
 const [selected,setSelected]=useState(()=>sessionStorage.getItem('domjudge.contest')||'')
 const contest=q.data?.find(x=>x.id===selected)??q.data?.find(x=>x.lifecycle==='started')??q.data?.[0]
 const isTeam=m.data?.roles.includes('team')??false
 const jury=m.data?.roles.some(r=>r==='jury'||r==='admin')??false
 const ballot=m.data?.roles.includes('balloon')??false
 const opsView=path==='/jury/balloons'&&!jury&&ballot
 const view=path.startsWith('/jury')&&jury?'jury':opsView?'ops':path.startsWith('/team')&&isTeam?'team':path==='/'||path.startsWith('/public')?'public':undefined
 const scoreboard=(view==='public'&&(path==='/'||path==='/public/scoreboard'))||view==='jury'&&path==='/jury/scoreboard'
 const teamBoard=view==='team'&&(path==='/team'||path==='/team/scoreboard')
 const boardScreen=JSON.stringify([path,contest?.id])
 const [selection,setSelection]=useState({screen:'',category:'',publicPreview:false})
 const activeSelection=selection.screen===boardScreen?selection:{screen:boardScreen,category:'',publicPreview:false}
 const {category,publicPreview}=activeSelection
 const audience=m.data?.user_id??null
 useContestSchedule(contest,audience,publicProblems)
 const boardSelection=scoreboard||teamBoard?{
  category,publicPreview,
  setCategory:(category:string)=>setSelection({...activeSelection,category}),
  setPreview:(publicPreview:boolean)=>setSelection({...activeSelection,publicPreview}),
  teamAudience:teamBoard&&audience?audience:undefined,
 }:undefined
 const feed=useContestUpdates(contest?.id,view,audience,scoreboard&&!publicPreview||teamBoard,publicPreview?'':category)
 const restricted=path.startsWith('/jury')||path.startsWith('/admin')
 const cdsAdmin=path.startsWith('/cds')&&path!=='/cds/scoreboard'
 const teamView=path.startsWith('/team')
 const needLogin=(restricted&&!jury&&!opsView)||(teamView&&!isTeam)
 async function signout(){
  token.set();c.clear();await nav({to:'/public/scoreboard'})
 }
 return <CapabilitiesContext.Provider value={capabilities}><ContestContext.Provider value={contest}>
  <header className="site-header"><Link to="/" className="logo">DOMjudge</Link>
  <nav aria-label="主导航"><Link to="/public/scoreboard">公榜</Link><Link to="/public/problems">题目</Link>{isTeam&&<Link to="/team">队伍</Link>}{jury&&<Link to="/jury">裁判台</Link>}{ballot&&!jury&&<Link to="/jury/balloons">气球工作台</Link>}{cds&&<Link to="/cds/scoreboard">CDS 榜单</Link>}{cds&&jury&&<Link to="/cds/awards">展示管理</Link>}</nav>
  <div className="row-control">{q.data&&q.data.length>0&&<select aria-label="当前比赛" value={contest?.id??''} onChange={e=>{setSelected(e.target.value);sessionStorage.setItem('domjudge.contest',e.target.value)}}>{q.data.map(x=><option key={x.id} value={x.id}>{x.name}</option>)}</select>}</div>
  {contest&&<ContestClock contest={contest}/>}{feed!=='idle'&&<span className="clock" role="status">{feed==='connected'?'实时事件已连接':feed==='connecting'?'连接实时事件…':'实时事件未连接'}</span>}
  <div className="user row-control">{m.data?.user_id?<>{s.data?.self_password_change&&<Link to="/account/password">修改密码</Link>}<Button onClick={signout}>退出</Button></>:<><Link to="/login">登录</Link>{capabilities.data?.registration===true&&<Link to="/register">注册</Link>}</>}</div>
  </header>
  <main><ErrorInfo error={q.error}/>
   {needLogin&&m.isPending?<p>读取当前账号…</p>:needLogin?<p role="status">{m.data?.user_id?'当前账号无权访问该页面。':<>请<Link to="/login">登录</Link>后访问该页面。</>}</p>:<>
    {restricted&&jury&&<nav className="tabbar toolbar" aria-label="裁判导航"><Link to="/jury">概览</Link><Link to="/jury/scoreboard">榜单</Link><Link to="/jury/submissions">提交</Link><Link to="/jury/rejudgings">重判</Link><Link to="/jury/clarifications">澄清</Link><Link to="/jury/balloons">气球</Link><Link to="/jury/shadow-differences">影子对比</Link><Link to="/jury/judgehosts">判题节点</Link><Link to="/jury/internal-errors">内部错误</Link><Link to="/admin">管理</Link></nav>}
    {cdsAdmin&&cds&&jury&&<nav className="tabbar toolbar" aria-label="CDS 导航"><Link to="/cds/awards">奖项</Link><Link to="/cds/media">媒体</Link><Link to="/cds/presentations">大屏</Link></nav>}
    {teamView&&<nav className="tabbar toolbar" aria-label="队伍导航"><Link to="/team">首页</Link><Link to="/team/scoreboard">榜单</Link><Link to="/team/problems">题目</Link>{printing&&<Link to="/team/print">打印</Link>}</nav>}{(path.startsWith('/cds')&&(!cds||cdsAdmin&&!jury))||(path==='/team/print'&&!printing)?<Empty label="此赛事未开放该页面。"/>:<ScoreboardSelectionContext.Provider value={boardSelection}><Outlet/></ScoreboardSelectionContext.Provider>}
   </>}
  </main>
 </ContestContext.Provider></CapabilitiesContext.Provider>
}
