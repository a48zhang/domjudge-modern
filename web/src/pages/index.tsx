import {Link} from '@tanstack/react-router'
import {Empty,ErrorInfo,Panel} from '../components/ui/primitives'
import {Clarifications,ContestClock,Contests,LifecycleActions,TeamMiniScoreboard,useClarifications,useContest} from '../features/contest'
import {SampleDetailsSettings,Submissions,SubmitForm,useHosts,useInternalErrors,useSubmissions} from '../features/judging'
import {useJudgehostPresence} from '../features/judging/presence'

export function Team(){return <div className="columns"><div><TeamMiniScoreboard/><SubmitForm/><Submissions embedded/></div><Clarifications/></div>}
export function Jury(){
 const submissions=useSubmissions(),hosts=useHosts(),errors=useInternalErrors(),contest=useContest()
 const clarifications=useClarifications(contest?.id??'')
 const presence=useJudgehostPresence(hosts.data)
 const replied=new Set(clarifications.data?.map(item=>item.reply_to_id).filter(Boolean))
 const unclaimed=clarifications.data?.filter(item=>item.team_id&&!item.published&&!item.reply_to_id&&!item.claim_user_id&&!replied.has(item.id)).length
 return <><h1>赛控概览</h1><ErrorInfo error={submissions.error||hosts.error||errors.error||clarifications.error}/><div className="columns">
 <Panel title="评测"><p>等待或执行中：{submissions.data?.filter(x=>!contest||x.contest_id===contest.id).filter(x=>x.status==='pending'||x.status==='running').length??'—'}</p><p>在线节点：{presence?.filter(status=>status==='online'||status==='warning').length??'—'}</p><p>未解决错误：{errors.data?.filter(x=>x.resolved===false).length??'—'}</p><p><Link to="/jury/clarifications">未认领澄清</Link>：{unclaimed??'—'}</p></Panel>
 <Panel title="赛程">{contest?<><p>{contest.name} · {contest.lifecycle}</p><ContestClock contest={contest}/><LifecycleActions key={contest.id} contest={contest}/></>:<Empty label="暂无比赛"/>}</Panel></div></>
}
export function Admin(){return <><h1>管理</h1><nav className="tabbar"><Link to="/jury/contests">比赛</Link><Link to="/jury/config-check">配置自检</Link><Link to="/jury/problems">题目</Link><Link to="/jury/teams">队伍</Link><Link to="/jury/users">用户</Link><Link to="/jury/languages">语言</Link><Link to="/jury/executables">可执行文件</Link></nav></>}

export function ContestManagement(){
 const contest=useContest()
 return <><Contests/>{contest&&<SampleDetailsSettings key={contest.id} contestId={contest.id}/>}</>
}
