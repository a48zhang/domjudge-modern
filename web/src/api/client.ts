import createClient from 'openapi-fetch'
import type { paths } from './schema'

export const endpoint = import.meta.env.VITE_API_BASE || ''
export const token = {
  get: () => sessionStorage.getItem('domjudge.access'),
  set: (value?: string) => value
    ? sessionStorage.setItem('domjudge.access', value)
    : sessionStorage.removeItem('domjudge.access'),
}
export const api = createClient<paths>({ baseUrl:endpoint })
api.use({onRequest({request}) {
  const credential=token.get()
  if (credential) request.headers.set('Authorization', `Bearer ${credential}`)
  return request
}})
export function get<T>(response: {data?:T,error?:unknown,response:Response}):T {
  if (!response.response.ok) {
    const e=response.error
    const msg=typeof e==='string' ? e : (typeof e==='object' && e!==null && 'message' in e ? String(e.message) : (typeof e==='object' && e!==null && 'error' in e ? String(e.error) : null))
    throw new Error(msg || `请求失败（${response.response.status}）`)
  }
  return response.data as T
}
export async function raw<T>(path:string, init?:RequestInit):Promise<T> {
  const headers = new Headers(init?.headers)
  const credential=token.get()
  if (credential) headers.set('Authorization', `Bearer ${credential}`)
  const resp=await fetch(endpoint+path,{...init,headers})
  if (!resp.ok) throw Error((await resp.text()).slice(0,500)||`请求失败（${resp.status}）`)
  return resp.status===204 ? undefined as T : resp.json()
}

export type RecordData = Record<string, unknown>
export const str = (v:unknown) => v == null ? '—' : String(v)
