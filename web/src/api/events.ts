export type ServerEvent={kind:string;id?:string;data:string}

export async function readEventStream(r:Response,receive:(event:ServerEvent)=>void) {
 if(!r.ok)throw Error((await r.text()).slice(0,500)||`实时连接失败（${r.status}）`)
 if(!r.body||!r.headers.get('content-type')?.includes('text/event-stream'))throw Error('响应未提供事件流。')
 const reader=r.body.pipeThrough(new TextDecoderStream()).getReader()
 let buffered=''
 try{
  for(;;){
   const part=await reader.read()
   if(part.done)return
   buffered=(buffered+part.value).replace(/\r\n/g,'\n')
   const blocks=buffered.split('\n\n')
   buffered=blocks.pop()??''
   for(const frame of blocks){
    const lines=frame.split('\n')
    const kind=lines.find(l=>l.startsWith('event:'))?.slice(6).trim()??'message'
    const id=lines.find(l=>l.startsWith('id:'))?.slice(3).trim()
    const data=lines.filter(l=>l.startsWith('data:')).map(l=>l.slice(5).replace(/^ /,'')).join('\n')
    if(data)receive({kind,id,data})
   }
  }
 }finally{await reader.cancel().catch(()=>{});reader.releaseLock()}
}
