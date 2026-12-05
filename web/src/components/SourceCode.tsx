import {useEffect,useRef} from 'react'
import {EditorState} from '@codemirror/state'
import {EditorView,lineNumbers} from '@codemirror/view'
import {HighlightStyle,syntaxHighlighting} from '@codemirror/language'
import {cpp} from '@codemirror/lang-cpp'
import {python} from '@codemirror/lang-python'
import {java} from '@codemirror/lang-java'
import {tags} from '@lezer/highlight'

const theme=EditorView.theme({
 '&':{fontSize:'13px',backgroundColor:'#fafafa',border:'1px solid #e4e4e7',borderRadius:'.4rem'},
 '.cm-scroller':{maxHeight:'65vh',overflow:'auto'},
 '.cm-gutters':{backgroundColor:'#f4f4f5',color:'#71717a'},
 '.cm-content':{padding:'0.4rem 0'},
})
const colors=HighlightStyle.define([
 {tag:tags.comment,color:'#71717a'}, {tag:tags.keyword,color:'#7e22ce'},
 {tag:tags.string,color:'#166534'}, {tag:tags.number,color:'#1d4ed8'},
 {tag:tags.typeName,color:'#0f766e'}, {tag:tags.operator,color:'#27272a'},
])
export default function SourceCode({content,name}:{content:string;name:string}){
 const host=useRef<HTMLDivElement>(null)
 useEffect(()=>{
  if(!host.current)return
  const extension=name.split('.').at(-1)?.toLowerCase()
  const language=extension==='py'?python():extension==='java'?java():['c','cc','cpp','cxx','h','hpp'].includes(extension??'')?cpp():[]
  const state=EditorState.create({doc:content,extensions:[theme,lineNumbers(),EditorState.readOnly.of(true),EditorView.editable.of(false),EditorView.contentAttributes.of({'aria-label':'源码'}),syntaxHighlighting(colors),language]})
  const editor=new EditorView({state,parent:host.current})
  return ()=>editor.destroy()
 },[content,name])
 return <div ref={host} />
}
