import {expect,it} from 'vitest'
import type {components} from '../../api/schema'
import {applyTeamOverlay,applyTeamScoreboardUpdate,type TeamOverlay,type TeamScoreboardState,type TeamScoreboardUpdate} from './team-scoreboard-patch'

type BoardRow=components['schemas']['BoardRow']
const team=(team_id:string,rank:number|null,first=false):BoardRow=>({
 team_id,name:team_id,rank,points:0,penalty:0,hidden:false,unofficial:rank===null,solved_count:0,
 cells:[{attempts:1,pending:0,solved:true,score:1,time:5,first_to_solve:first}],
})
const base=()=>({problems:[{id:'p',label:'A'}],rows:[team('B',1,true),team('U',null),team('A',2),team('C',3)]})
const ownMoved:TeamOverlay={remove:2,insert:0,own:team('A',1,true),shift:{from:0,to:3,by:1},clear_firsts:[[0,0]]}
const compact=(rows:BoardRow[])=>rows.map(row=>[row.team_id,row.rank,row.cells[0].first_to_solve])

it('moves a visible own row, applying rank and first corrections to original baseline indices',()=>{
 const board=base()
 const result=applyTeamOverlay(board,ownMoved)
 expect(result.own_team_id).toBe('A')
 expect(result.problems).toBe(board.problems)
 expect(compact(result.rows)).toEqual([['A',1,true],['B',2,false],['U',null,false],['C',3,false]])
 expect(result.rows[2]).toBe(board.rows[1])
 expect(result.rows[3]).toBe(board.rows[3])
 expect(compact(board.rows)).toEqual([['B',1,true],['U',null,false],['A',2,false],['C',3,false]])
})

it('inserts a hidden own row without removing another team or shifting null ranks',()=>{
 const board=base()
 const own={...team('H',1,true),hidden:true}
 const result=applyTeamOverlay(board,{remove:null,insert:0,own,shift:{from:0,to:4,by:1},clear_firsts:[[0,0]]})
 expect(result.own_team_id).toBe('H')
 expect(result.rows[0]).toBe(own)
 expect(compact(result.rows)).toEqual([['H',1,true],['B',2,false],['U',null,false],['A',3,false],['C',4,false]])
})

it('combines baseline replay and an own overlay atomically, detecting duplicates and a missed base',()=>{
 const initial=base()
 const state:TeamScoreboardState={
  baseline:{board:initial,version:'b1'},overlay_version:'o1',
  board:applyTeamOverlay(initial,{remove:2,insert:2,own:team('A',2),shift:null,clear_firsts:[]}),
 }
 const update:TeamScoreboardUpdate={
  baseline_from:'b1',baseline_version:'b3',overlay_version:'o2',overlay:ownMoved,
  baseline_patches:[
   {base:'b1',next:'b2',upserts:[{...team('C',3),name:'Renamed'}],remove:[]},
   {base:'b2',next:'b3',upserts:[{...team('B',1,true),name:'Opponent'}],remove:[]},
  ],
 }
 const applied=applyTeamScoreboardUpdate(state,update)
 expect(applied.kind).toBe('applied')
 expect(applied.state.baseline.version).toBe('b3')
 expect(applied.state.board.rows.map(row=>row.name)).toEqual(['A','Opponent','U','Renamed'])
 const duplicate=applyTeamScoreboardUpdate(applied.state,update)
 expect(duplicate.kind).toBe('duplicate')
 expect(duplicate.state).toBe(applied.state)
 const gap=applyTeamScoreboardUpdate(state,{...update,baseline_patches:update.baseline_patches?.slice(0,1)})
 expect(gap.kind).toBe('refresh')
 expect(gap.state).toBe(state)
 const ownOnly=applyTeamScoreboardUpdate(applied.state,{
  baseline_from:'b3',baseline_version:'b3',overlay_version:'o3',overlay:{...ownMoved,own:{...ownMoved.own,name:'Own update'}},
 })
 expect(ownOnly.kind).toBe('applied')
 expect(ownOnly.state.baseline).toBe(applied.state.baseline)
 expect(ownOnly.state.board.rows[0].name).toBe('Own update')
})
