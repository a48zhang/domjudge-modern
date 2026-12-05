import {expect,it} from 'vitest'
import type {components} from '../../api/schema'
import {applyScoreboardPatch,type ScoreboardSnapshot} from './scoreboard-patch'

type BoardRow=components['schemas']['BoardRow']
const team=(team_id:string,rank:number|null,first=false):BoardRow=>({
 team_id,name:team_id,rank,points:0,penalty:0,hidden:false,unofficial:rank===null,solved_count:0,
 cells:[{attempts:1,pending:0,solved:true,score:1,time:5,first_to_solve:first}],
})
const original=():ScoreboardSnapshot=>({
 version:'v1',
 board:{problems:[{id:'p',label:'A'}],rows:[team('B',1,true),team('A',2),team('remove',3),team('U1',null),team('U2',null)]},
})

it('applies authoritative rank ties, unranked order, removals and first-solve transfer',()=>{
 const state=original()
 const result=applyScoreboardPatch(state,{
  base:'v1',next:'v2',remove:['remove'],
  upserts:[team('A',1,true),team('B',1),team('new',2)],
  placement:[['B',1],['new',2],['A',2],['U2',null],['U1',null]],
 })
 expect(result.kind).toBe('applied')
 expect(result.state.version).toBe('v2')
 expect(result.state.board.problems).toBe(state.board.problems)
 expect(result.state.board.rows.map(row=>[row.team_id,row.rank,row.cells[0].first_to_solve])).toEqual([
  ['B',1,false],['new',2,false],['A',2,true],['U2',null,false],['U1',null,false],
 ])
 expect(state.board.rows.map(row=>row.team_id)).toEqual(['B','A','remove','U1','U2'])
 expect(state.board.rows[0].cells[0].first_to_solve).toBe(true)
})

it('retains positional ordering for row-only deltas and processes replay or a missed baseline',()=>{
 const state=original()
 const patch={base:'v1',next:'v2',remove:[],upserts:[{...team('A',2),name:'Renamed'}]}
 const result=applyScoreboardPatch(state,patch)
 expect(result.state.board.rows.map(row=>row.name)).toEqual(['B','Renamed','remove','U1','U2'])
 const duplicate=applyScoreboardPatch(result.state,patch)
 expect(duplicate.kind).toBe('duplicate')
 expect(duplicate.state).toBe(result.state)
 const gap=applyScoreboardPatch(state,{...patch,base:'v2',next:'v3'})
 expect(gap.kind).toBe('refresh')
 expect(gap.state).toBe(state)
})
