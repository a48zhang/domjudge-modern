import {execFileSync} from 'node:child_process'
import {expect,test} from '@playwright/test'

test.skip(!!process.env.DJ_WEB_REAL_API,'synthetic CDS recording response')

test('CDS media plays a recorded clip inside the browser',async({page})=>{
 const clip=execFileSync(process.env.CDS_FFMPEG??'ffmpeg',[
  '-nostdin','-loglevel','error','-f','lavfi','-i','testsrc2=size=128x72:rate=12','-t','2',
  '-c:v','libx264','-movflags','frag_keyframe+empty_moov','-f','mp4','pipe:1',
 ])
 const id='019441d4-0000-7000-8000-000000000091'
 const path='/api/cds/recordings/'+id+'/video'
 await page.addInitScript(({id,path,bytes})=>{
  sessionStorage.setItem('domjudge.access','test-jury')
  sessionStorage.setItem('domjudge.cds.access','test-cds')
  const fetchOriginal=window.fetch.bind(window)
  window.fetch=(input,init)=>{
   const url=new URL(input instanceof Request?input.url:String(input),location.href)
   if(url.pathname==='/api/capabilities')return Promise.resolve(Response.json({printing:false,cds:true}))
   if(/^\/cds-api\/api\/cds\/contests\/[^/]+\/media$/.test(url.pathname))return Promise.resolve(Response.json([
    {id,kind:'reaction_video',name:'Fixture reaction',url:path},
   ]))
   if(url.pathname==='/cds-api'+path){
    const authorized=new Headers(init?.headers).get('authorization')==='Bearer test-cds'
    return Promise.resolve(authorized?new Response(new Uint8Array(bytes),{headers:{'Content-Type':'video/mp4'}}):new Response(null,{status:403}))
   }
   return fetchOriginal(input,init)
  }
 },{id,path,bytes:[...clip]})
 await page.goto('/cds/media')
 await page.getByRole('button',{name:'播放回放'}).click()
 const video=page.getByLabel('反应视频',{exact:true})
 await expect.poll(()=>video.evaluate((node:HTMLVideoElement)=>[node.videoWidth,node.videoHeight])).toEqual([128,72])
 await video.evaluate((node:HTMLVideoElement)=>node.play())
 await expect.poll(()=>video.evaluate((node:HTMLVideoElement)=>node.currentTime)).toBeGreaterThan(0.2)
 await page.getByRole('button',{name:'关闭回放'}).click()
 await expect(video).toHaveCount(0)
})
