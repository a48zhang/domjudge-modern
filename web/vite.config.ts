import {fileURLToPath,URL} from 'node:url'
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig(({mode})=>({
 publicDir:mode==='mock'?'mock-public':false,
 resolve:{alias:{'@':fileURLToPath(new URL('./src',import.meta.url))}},
 plugins:[react(),tailwindcss()],
 server:{proxy:{
  '/api':process.env.VITE_DEV_API??'http://127.0.0.1:9000',
  ...(process.env.VITE_DEV_CDS?{'/cds-api':{target:process.env.VITE_DEV_CDS,rewrite:(path:string)=>path.replace(/^\/cds-api/,'')}}:{}),
 }},
}))
