import {useState,type FormEvent} from 'react'
import {useQueryClient} from '@tanstack/react-query'
import {api,get} from '../../api/client'
import {Button,ErrorInfo,Input,Panel} from '../../components/ui/primitives'

type PasswordTarget={id:string;username:string}

export function PasswordForm({target,close}:{target?:PasswordTarget;close?:()=>void}){
 const q=useQueryClient()
 const [pending,setPending]=useState(false),[updated,setUpdated]=useState(false),[error,setError]=useState<unknown>()
 async function submit(event:FormEvent<HTMLFormElement>){
  event.preventDefault()
  const form=event.currentTarget
  const fields=new FormData(form)
  const new_password=String(fields.get('new_password')??'')
  setPending(true);setUpdated(false);setError(undefined)
  try{
   if(target){
    get(await api.PUT('/api/identity/users/{id}/password',{params:{path:{id:target.id}},body:{new_password}}))
    void q.invalidateQueries({queryKey:['identity','audit']})
   }else{
    const response=await api.PUT('/api/identity/password',{body:{current_password:String(fields.get('current_password')??''),new_password}})
    if(response.response.status===401)throw new Error('当前密码不正确，请重新输入。')
    if(response.response.status===403&&response.error?.error==='self_password_change_disabled')
     throw new Error('当前未开放自助修改密码。')
    get(response)
   }
   setUpdated(true)
  }catch(cause){setError(cause)}
  finally{form.reset();setPending(false)}
 }
 return <Panel title={target?`重置密码：${target.username}`:'修改密码'}>
  <form className="stack" onSubmit={submit}>
   {!target&&<label>当前密码<Input name="current_password" type="password" autoComplete="current-password" maxLength={1024} required disabled={pending}/></label>}
   <label>新密码<Input name="new_password" type="password" autoComplete="new-password" maxLength={1024} required disabled={pending}/></label>
   <p className="muted">新密码长度为 8 至 1024 字节。</p>
   <ErrorInfo error={error}/>
   <div className="toolbar"><Button className="primary" disabled={pending}>{target?'保存新密码':'修改密码'}</Button>
    {close&&<Button type="button" disabled={pending} onClick={close}>关闭密码重置</Button>}
    {updated&&<span role="status">{target?'密码已重置。':'密码已修改。'}</span>}
   </div>
  </form>
 </Panel>
}
