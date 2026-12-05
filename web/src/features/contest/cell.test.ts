import {describe,expect,it} from 'vitest'
import {cellPresentation} from './cell'

const cell={attempts:0,pending:0,solved:false,time:null,score:0,first_to_solve:false}
describe('scoreboard row rendering',()=>{
 it('does not present a frozen pending judgement as a failed attempt',()=>{
  expect(cellPresentation({...cell,attempts:2,pending:1})).toEqual({style:'frozen',label:'待测 1'})
 })
 it('retains verdict and timestamp for a first solve',()=>{
  expect(cellPresentation({...cell,attempts:2,solved:true,time:34,score:1,first_to_solve:true})).toEqual({style:'first',label:'2 / 34'})
 })
})
