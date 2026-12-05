import type {components} from '../../api/schema'
type Cell=components['schemas']['Cell']

export function cellPresentation(c:Cell){
 if(c.first_to_solve)return {style:'first',label:`${c.attempts} / ${c.time??'—'}`}
 if(c.solved)return {style:'accepted',label:`${c.attempts} / ${c.time??'—'}`}
 if(c.pending)return {style:'frozen',label:`待测 ${c.pending}`}
 if(c.score>0)return {style:'accepted',label:String(c.score)}
 if(c.attempts)return {style:'wrong',label:String(c.attempts)}
 return {style:'',label:'—'}
}
