import {execFileSync} from 'node:child_process'
import {createHash} from 'node:crypto'
import {expect,type Page} from '@playwright/test'

export async function verifyLiveDiagnostics(page:Page,input:{
 submissionId:string;contestId:string;username:string;password:string
}){
 const db=process.env.DJ_WEB_DIAGNOSTICS_DB
 if(!db)return
 const s3=new URL(process.env.DOJ_S3_ENDPOINT!)
 if(new URL(db).hostname!=='127.0.0.1'||s3.hostname!=='127.0.0.1')throw new Error('Diagnostic fixture needs disposable, loopback Postgres and S3')
 const signature=`aws:amz:${process.env.DOJ_S3_REGION??'us-east-1'}:s3`
 function put(text:string){
  const hash=createHash('sha256').update(text).digest('hex')
  execFileSync('curl',['--fail','--silent','--show-error','--aws-sigv4',signature,'--user',`${process.env.AWS_ACCESS_KEY_ID}:${process.env.AWS_SECRET_ACCESS_KEY}`,'--data-binary','@-','-X','PUT',`${s3.origin}/${process.env.DOJ_S3_BUCKET}/blobs/sha256/${hash}`],{input:text})
  return hash
 }
 const compare=put('Expected: 42\nReceived: 14')
 const validator=put('Validator fixture: trailing newline')
 const interaction=put('contestant > 14\nvalidator > 42')
 execFileSync('psql',[db,'-X','-q','-v','ON_ERROR_STOP=1','-v','submission_id='+input.submissionId,
  '-v','compare='+compare,'-v','validator='+validator,'-v','interaction='+interaction],{input:`
 WITH marked AS (
  UPDATE judge_tasks q SET status='done', result=jsonb_build_object(
    'validator_log_key', :'validator'::text, 'interaction_log_key', :'interaction'::text)
  FROM submissions s
  WHERE s.id=:'submission_id'::uuid AND q.judging_id=s.active_judging_id AND q.kind='testcase'
  RETURNING q.id,q.judging_id,q.testcase_id,q.payload
 )
 INSERT INTO runs(id,task_id,judging_id,testcase_id,verdict,cpu_time_ms,wall_time_ms,mem_kb,output_diff_key)
 SELECT gen_random_uuid(),id,judging_id,testcase_id,
  CASE WHEN payload->>'group' LIKE 'data/sample%' THEN 'AC' ELSE 'WA' END, 11, 19, 3200,
  :'compare'::text FROM marked;
 `})
 await page.goto('/team/submissions/'+input.submissionId)
 await expect(page.getByRole('heading',{name:input.submissionId,exact:true})).toBeVisible()
 await expect(page.getByText('展开样例运行详情')).toHaveCount(0)
 async function signIn(username:string,password:string){
  await page.goto('/login')
  await page.getByRole('textbox',{name:'用户名'}).fill(username)
  await page.getByLabel('密码').fill(password)
  await page.getByRole('button',{name:'登录',exact:true}).click()
 }
 await signIn(process.env.DJ_WEB_REAL_USER!,process.env.DJ_WEB_REAL_PASSWORD!)
 await expect(page).toHaveURL(/\/jury$/)
 await page.goto('/jury/contests')
 await page.getByRole('combobox',{name:'当前比赛'}).selectOption(input.contestId)
 const toggle=page.getByLabel('允许选手查看本队提交的样例判定、CPU 与墙钟用时')
 await expect(toggle).not.toBeChecked()
 await Promise.all([page.waitForResponse(r=>r.url().includes('/sample-details')&&r.request().method()==='PUT'&&r.ok()),toggle.click()])
 await expect(toggle).toBeChecked()
 await page.goto('/jury/submissions/'+input.submissionId)
 const staff=page.getByRole('table',{name:'测试点运行结果'})
 const secret=staff.getByRole('row').filter({hasText:'hidden'})
 await expect(secret).toBeVisible()
 await secret.getByRole('button',{name:/对比输出/}).click()
 await expect(page.getByLabel('对比输出',{exact:true})).toContainText('Expected: 42')
 await secret.getByRole('button',{name:/校验器日志/}).click()
 await expect(page.getByLabel('校验器日志',{exact:true})).toContainText('trailing newline')
 await secret.getByRole('button',{name:/交互记录/}).click()
 await expect(page.getByLabel('交互记录',{exact:true})).toContainText('validator > 42')
 await signIn(input.username,input.password)
 await expect(page).toHaveURL(/\/team$/)
 await page.goto('/team/submissions/'+input.submissionId)
 await page.getByText('展开样例运行详情').click()
 const sample=page.getByRole('table',{name:'样例运行结果'})
 await expect(sample.getByRole('row').filter({hasText:'样例 1'})).toContainText('19')
 await expect(sample.getByRole('row')).toHaveCount(2)
 await expect(sample.getByRole('columnheader',{name:'内存 KiB'})).toHaveCount(0)
 await expect(page.getByRole('button',{name:/交互记录|校验器日志|对比输出/})).toHaveCount(0)
}
