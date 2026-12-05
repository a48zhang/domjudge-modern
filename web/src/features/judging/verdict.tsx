import {str} from '../../api/client'

export function VerdictBadge({verdict,late=false}:{verdict:unknown;late?:boolean}){
 const value=str(verdict),style=['AC','accepted','correct'].includes(value)?'accepted':value==='—'||value==='pending'||value==='running'?'':'wrong'
 const result=<span className={`status ${style}`}>{value}</span>
 return late?<><span className="status">迟交</span>{value!=='—'&&result}</>:result
}
