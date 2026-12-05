import type { ComponentProps, ReactNode } from 'react'
import {Button as ShadcnButton} from './button'
import {Input as ShadcnInput} from './input'
export const Button = ({className='',...rest}:ComponentProps<typeof ShadcnButton>) => <ShadcnButton variant={className.includes('primary')?'default':'outline'} size="sm" className={`btn ${className}`} {...rest} />
export const Input = ({className='',...rest}:ComponentProps<typeof ShadcnInput>) => <ShadcnInput className={`input ${className}`} {...rest} />
export const ErrorInfo = ({error}: {error:unknown}) => error ? <div role="alert" className="error">{error instanceof Error ? error.message : String(error)}</div> : null
export const Panel = ({title,children}:{title:string;children:ReactNode}) => <section className="panel"><h2>{title}</h2>{children}</section>
export const Empty = ({label='暂无记录'}:{label?:string}) => <p className="muted">{label}</p>
