import type {components} from '../../api/schema'
import {applyScoreboardPatch,type ScoreboardPatch,type ScoreboardSnapshot} from './scoreboard-patch'

type Board=components['schemas']['Board']
type BoardRow=components['schemas']['BoardRow']
type TeamBoard=Board & {own_team_id?:string}

export type TeamOverlay={
 remove:number|null
 insert:number
 own:BoardRow
 /** Half-open range of original baseline indices. */
 shift:{from:number;to:number;by:number}|null
 clear_firsts:[rowIndex:number,problemIndex:number][]
}
export type TeamScoreboardState={
 baseline:ScoreboardSnapshot
 overlay_version:string
 board:TeamBoard
}
export type TeamScoreboardUpdate={
 baseline_from:string
 baseline_version:string
 baseline_patches?:ScoreboardPatch[]
 overlay_version:string
 overlay:TeamOverlay|null
}
type TeamScoreboardResult={
 kind:'applied'|'duplicate'|'refresh'
 state:TeamScoreboardState
}

/** Apply the server's positions, rank shift and first-solve corrections. */
export function applyTeamOverlay(baseline:Board,overlay:TeamOverlay|null):TeamBoard{
 if(!overlay)return baseline
 const clearByRow=new Map<number,Set<number>>()
 for(const [row,problem] of overlay.clear_firsts){
  const problems=clearByRow.get(row)??new Set<number>()
  problems.add(problem)
  clearByRow.set(row,problems)
 }

 const rows:BoardRow[]=[]
 for(const [index,row] of baseline.rows.entries()){
  if(index===overlay.remove)continue
  const shift=overlay.shift
  const rank=shift&&typeof row.rank==='number'&&index>=shift.from&&index<shift.to
   ?row.rank+shift.by:row.rank
  const clear=clearByRow.get(index)
  const cells=clear?row.cells.map((cell,problem)=>
   clear.has(problem)&&cell.first_to_solve?{...cell,first_to_solve:false}:cell):row.cells
  rows.push(rank===row.rank&&cells===row.cells?row:{...row,rank,cells})
 }
 rows.splice(overlay.insert,0,overlay.own)
 return {...baseline,rows,own_team_id:overlay.own.team_id}
}

/** Commit a baseline and its matching own overlay together, or keep the old pair. */
export function applyTeamScoreboardUpdate(state:TeamScoreboardState,update:TeamScoreboardUpdate):TeamScoreboardResult{
 let baseline=state.baseline
 if(baseline.version===update.baseline_version&&state.overlay_version===update.overlay_version){
  return {kind:'duplicate',state}
 }
 if(baseline.version!==update.baseline_version){
  if(baseline.version!==update.baseline_from)return {kind:'refresh',state}
  for(const patch of update.baseline_patches??[]){
   const result=applyScoreboardPatch(baseline,patch)
   if(result.kind==='refresh')return {kind:'refresh',state}
   baseline=result.state
  }
  if(baseline.version!==update.baseline_version)return {kind:'refresh',state}
 }
 return {kind:'applied',state:{
  baseline,
  overlay_version:update.overlay_version,
  board:applyTeamOverlay(baseline.board,update.overlay),
 }}
}
