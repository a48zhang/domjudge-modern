import {createRoot} from 'react-dom/client'
import {QueryClient,QueryClientProvider} from '@tanstack/react-query'
import {createRootRoute,createRoute,createRouter,lazyRouteComponent,RouterProvider,useParams,useSearch} from '@tanstack/react-router'
import {Empty} from './components/ui/primitives'
import {AuthForm,ChangePassword,Registration,Users} from './features/identity'
import {Balloons,Teams,PrintJobs,Clarifications,ConfigChecker,Scoreboard,useContest} from './features/contest'
import {Catalog,Problems} from './features/problems'
import {ContestProblemPage} from './features/problems/contest-catalog'
import {Hosts,InternalErrors,RejudgingDetail,Rejudgings,SubmissionDetail,Submissions} from './features/judging'
import {ShadowDifferences} from './features/contest/interop'
import {Layout} from './layouts'
import {Team,Jury,Admin,ContestManagement} from './pages'
import './styles.css'

const root=createRootRoute({component:Layout,notFoundComponent:()=> <Empty label="页面不存在。"/>})
const home=createRoute({getParentRoute:()=>root,path:'/',component:()=> <Scoreboard/>})
const publicScore=createRoute({getParentRoute:()=>root,path:'/public/scoreboard',component:()=> <Scoreboard/>})
const publicProblems=createRoute({getParentRoute:()=>root,path:'/public/problems',component:()=> <ContestProblemPage publicOnly/>})
const login=createRoute({getParentRoute:()=>root,path:'/login',component:()=> <AuthForm/>})
const register=createRoute({getParentRoute:()=>root,path:'/register',component:Registration})
const changePassword=createRoute({getParentRoute:()=>root,path:'/account/password',component:ChangePassword})
const team=createRoute({getParentRoute:()=>root,path:'/team',component:Team})
const teamProblems=createRoute({getParentRoute:()=>root,path:'/team/problems',component:ContestProblemPage})
const teamScore=createRoute({getParentRoute:()=>root,path:'/team/scoreboard',component:()=> <Scoreboard mode="team"/>})
const teamSub=createRoute({getParentRoute:()=>root,path:'/team/submissions/$id',component:()=>{const {id}=useParams({from:'/team/submissions/$id'});return <SubmissionDetail id={id}/>}})
const nativeSubmitDetail=createRoute({getParentRoute:()=>root,path:'/team/submission/$id',component:()=>{const {id}=useParams({from:'/team/submission/$id'});return <SubmissionDetail id={id}/>}})
const jury=createRoute({getParentRoute:()=>root,path:'/jury',component:Jury})
const jurySub=createRoute({getParentRoute:()=>root,path:'/jury/submissions',component:()=> <Submissions jury/>})
const jurySubDetail=createRoute({getParentRoute:()=>root,path:'/jury/submissions/$id',
 validateSearch:s=>({judging_id:typeof s.judging_id==='string'?s.judging_id:undefined}),
 component:()=>{const {id}=useParams({from:'/jury/submissions/$id'});const {judging_id}=useSearch({from:'/jury/submissions/$id'});return <SubmissionDetail id={id} jury judgingId={judging_id}/>}})
const juryRejudging=createRoute({getParentRoute:()=>root,path:'/jury/rejudgings',component:Rejudgings})
const juryRejudgingDetail=createRoute({getParentRoute:()=>root,path:'/jury/rejudgings/$id',component:()=>{const {id}=useParams({from:'/jury/rejudgings/$id'});return <RejudgingDetail id={id}/>}})
const juryScore=createRoute({getParentRoute:()=>root,path:'/jury/scoreboard',component:()=> <Scoreboard mode="jury"/>})
const juryClarifications=createRoute({getParentRoute:()=>root,path:'/jury/clarifications',component:()=> <Clarifications jury/>})
const juryHosts=createRoute({getParentRoute:()=>root,path:'/jury/judgehosts',component:Hosts})
const juryErrors=createRoute({getParentRoute:()=>root,path:'/jury/internal-errors',component:InternalErrors})
const configCheck=createRoute({getParentRoute:()=>root,path:'/jury/config-check',component:ConfigChecker})
const juryContests=createRoute({getParentRoute:()=>root,path:'/jury/contests',component:ContestManagement})
const juryProblems=createRoute({getParentRoute:()=>root,path:'/jury/problems',component:()=> <Problems jury/>})
const juryUsers=createRoute({getParentRoute:()=>root,path:'/jury/users',component:Users})
const juryLanguages=createRoute({getParentRoute:()=>root,path:'/jury/languages',component:()=> <Catalog type="languages"/>})
const juryExecutables=createRoute({getParentRoute:()=>root,path:'/jury/executables',component:()=> <Catalog type="executables"/>})
const juryTeams=createRoute({getParentRoute:()=>root,path:'/jury/teams',component:Teams})
const shadow=createRoute({getParentRoute:()=>root,path:'/jury/shadow-differences',component:()=> <ShadowDifferences id={useContest()?.id}/>})
const juryBalloons=createRoute({getParentRoute:()=>root,path:'/jury/balloons',component:Balloons})
const teamPrint=createRoute({getParentRoute:()=>root,path:'/team/print',component:PrintJobs})
const cdsBoard=createRoute({getParentRoute:()=>root,path:'/cds/scoreboard',component:lazyRouteComponent(()=>import('./features/cds'),'CdsScoreboard')})
const cdsAwards=createRoute({getParentRoute:()=>root,path:'/cds/awards',component:lazyRouteComponent(()=>import('./features/cds'),'CdsAwards')})
const cdsMedia=createRoute({getParentRoute:()=>root,path:'/cds/media',component:lazyRouteComponent(()=>import('./features/cds'),'CdsMedia')})
const cdsPresentations=createRoute({getParentRoute:()=>root,path:'/cds/presentations',component:lazyRouteComponent(()=>import('./features/cds'),'CdsPresentations')})
const admin=createRoute({getParentRoute:()=>root,path:'/admin',component:Admin})
const tree=root.addChildren([home,publicScore,publicProblems,login,register,changePassword,team,teamProblems,teamScore,teamSub,nativeSubmitDetail,jury,jurySub,jurySubDetail,juryRejudging,juryRejudgingDetail,juryScore,juryClarifications,juryHosts,juryErrors,configCheck,juryContests,juryProblems,juryUsers,juryLanguages,juryExecutables,juryTeams,juryBalloons,shadow,teamPrint,cdsBoard,cdsAwards,cdsMedia,cdsPresentations,admin])
const router=createRouter({routeTree:tree})
declare module '@tanstack/react-router' {interface Register{router:typeof router}}
const queryClient=new QueryClient({defaultOptions:{queries:{retry:false,staleTime:10_000},mutations:{retry:false}}})
async function start(){
 if(import.meta.env.DEV&&import.meta.env.VITE_ENABLE_MOCKS==='true'){
  const {worker}=await import('./mocks/browser')
  await worker.start({onUnhandledRequest:'bypass'})
 }
 createRoot(document.getElementById('root')!).render(<QueryClientProvider client={queryClient}><RouterProvider router={router}/></QueryClientProvider>)
}
void start()
