import {useState} from 'react'
import {useContestProblems} from '../contest/problem-catalog'
import {Button,Empty,ErrorInfo} from '../../components/ui/primitives'
import {useContest} from '../contest/context'
import {Materials} from './index'

export function ContestProblemPage({publicOnly=false}:{publicOnly?:boolean}){
 const id=useContest()?.id
 return <><h1>题目</h1>{id?<ContestProblems key={id} id={id} publicOnly={publicOnly}/>:<Empty label="请选择比赛。"/>}</>
}

function ContestProblems({id,publicOnly}:{id:string;publicOnly:boolean}){
 const [selected,setSelected]=useState<string>()
 const q=useContestProblems(id,publicOnly)
 return <>
  <ErrorInfo error={q.error}/>
  {q.data?.length?<div className="table-wrap"><table aria-label="比赛题目">
   <thead><tr><th>题号</th><th>题目</th></tr></thead>
   <tbody>{q.data.map(problem=><tr key={problem.id}><td>{problem.label}</td><td>
    <Button aria-pressed={selected===problem.id} onClick={()=>setSelected(problem.id)}>{problem.name}</Button>
   </td></tr>)}</tbody>
  </table></div>:q.isSuccess?<Empty label="暂无题目"/>:null}
  {selected&&<Materials key={selected} id={selected} contestId={id} publicOnly={publicOnly}/>}
 </>
}
