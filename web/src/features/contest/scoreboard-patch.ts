import type {components} from '../../api/schema'

type Board=components['schemas']['Board']
type BoardRow=components['schemas']['BoardRow']

export type ScoreboardPatch={
 base:string
 next:string
 upserts:BoardRow[]
 remove:string[]
 /** Complete authoritative row order and ranks when placement changes. */
 placement?:[team_id:string,rank:number|null][]
}
export type ScoreboardSnapshot<T extends Board=Board>={board:T;version:string}
export type ScoreboardPatchResult<T extends Board>={
 kind:'applied'|'duplicate'|'refresh'
 state:ScoreboardSnapshot<T>
}

/** Merge rendered rows and placement only. Every rank and score comes from the server. */
export function applyScoreboardPatch<T extends Board>(
 state:ScoreboardSnapshot<T>,
 patch:ScoreboardPatch,
):ScoreboardPatchResult<T>{
 if(state.version===patch.next)return {kind:'duplicate',state}
 if(state.version!==patch.base)return {kind:'refresh',state}

 const byTeam=new Map(state.board.rows.map(row=>[row.team_id,row]))
 for(const id of patch.remove)byTeam.delete(id)
 for(const row of patch.upserts)byTeam.set(row.team_id,row)

 const rows=patch.placement===undefined?[...byTeam.values()]:patch.placement.map(([id,rank])=>{
  const row=byTeam.get(id)!
  return row.rank===rank?row:{...row,rank}
 })
 return {kind:'applied',state:{version:patch.next,board:{...state.board,rows}}}
}
