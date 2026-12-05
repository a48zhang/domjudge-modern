import os, secrets, stat, subprocess
from concurrent.futures import ThreadPoolExecutor
import base64, datetime as dt, io, json, pathlib, sys, time, urllib.error, urllib.request, uuid, zipfile

upstream='http://127.0.0.1:18080/api'
core='http://127.0.0.1:18081/api'
admin=('admin', pathlib.Path('install/domserver/etc/initial_admin_password.secret').read_text().strip())
reader=('shadow_fixture_reader', pathlib.Path('run/reader').read_text().strip())
modern=('admin', pathlib.Path('run/core_admin').read_text().strip())
team=('demo','demo')

def req(base,path,auth=None,method='GET',body=None,ft=None,expected=(200,)):
    h={'Accept':'application/json'}
    if isinstance(auth,str): h['Authorization']='Bearer '+auth
    elif auth: h['Authorization']='Basic '+base64.b64encode((':'.join(auth)).encode()).decode()
    if body is not None:
        h['Content-Type']=ft or 'application/json'
        if not ft: body=json.dumps(body).encode()
    r=urllib.request.Request(base+path,data=body,method=method,headers=h)
    try: res=urllib.request.urlopen(r,timeout=55)
    except urllib.error.HTTPError as e: res=e
    if res.status not in expected:
        note=res.read(800).decode(errors='replace')
        raise RuntimeError(f'{method} {path}: HTTP{res.status}: {note}')
    return res

def j(*a,**kw):
    with req(*a,**kw) as res: return json.load(res)

def multipart(parts):
    b='fixture'+uuid.uuid4().hex
    body=[]
    for name,filename,data in parts:
        extra=f'; filename="{filename}"' if filename else ''
        body.extend([f'--{b}\r\nContent-Disposition: form-data; name="{name}"{extra}\r\n\r\n'.encode(),data,b'\r\n'])
    body.append(f'--{b}--\r\n'.encode())
    return b''.join(body), 'multipart/form-data; boundary='+b

assert j(upstream,'/contests',admin)==[]
j(upstream,'/users',admin,'POST',{'username':reader[0],'password':reader[1],'name':'Shadow fixture reader','roles':['api_reader']},expected=(201,))
assert any(x.get('username')==reader[0] for x in j(upstream,'/users',reader))
auth=j(core,'/identity/login',method='POST',body={'username':'admin','password':modern[1]})['access_token']
secret=secrets.token_hex(12)
[usr,hostuser]=j(core,'/identity/users/batch',auth,'POST',{'accounts':[
 {'username':'dual-team','password':secret,'roles':['team']},
 {'username':'dual-worker','password':secret,'roles':['judgehost']},
]},expected=(201,))
worker=j(core,'/judging/hosts',auth,'POST',{'user_id':hostuser['user']['id'],'hostname':'shadow-dual-modern'},expected=(201,))
def login(login_name):
 return j(core,'/identity/login',method='POST',body={'username':login_name,'password':secret})['access_token']
team_auth=login('dual-team')
worker_auth=login('dual-worker')
worker_token=j(core,'/identity/tokens',worker_auth,'POST',{'scopes':['judgehost']},expected=(201,))['token']
src=b'#include <iostream>\nint main(){int a,b; if(std::cin>>a>>b) std::cout << a+b << "\\n";}\n'
pkg=io.BytesIO()
with zipfile.ZipFile(pkg,'w') as z:
 for line,val in {'problem.yaml':'name: Sum\n','domjudge-problem.ini':'name = "Sum"\nshort-name = A\nexternalid = sum\ntimelimit = 2\n','problem_statement/problem.md':'Read two integers and print their sum.','data/sample/01.in':'12 30\n','data/sample/01.ans':'42\n','data/secret/01.in':'2 5\n','data/secret/01.ans':'7\n'}.items():z.writestr(line,val)
c=j(core,'/contests',auth,'POST',{'external_id':'shadow-dual','name':'Shadow dual','public':True},expected=(201,))
local=c['id']
problem=j(core,'/problems',auth,'POST',{'external_id':'sum','name':'Sum','visibility':'public'},expected=(201,))['id']
version=j(core,f'/problems/{problem}/versions',auth,'POST',pkg.getvalue(),ft='application/zip',expected=(201,))['id']
j(core,f'/problems/{problem}/active-version',auth,'PUT',{'version_id':version})
j(core,f'/contests/{local}/problems',auth,'PUT',{'problem_id':problem,'short_name':'A'})
local_team=j(core,f'/contests/{local}/teams',auth,'PUT',{'external_id':'demo','name':'Demo team','user_id':usr['user']['id']})['id']
comp=io.BytesIO()
with zipfile.ZipFile(comp,'w') as z:
 entry=zipfile.ZipInfo('run')
 entry.create_system=3
 entry.external_attr=(stat.S_IFREG|0o755)<<16
 z.writestr(entry,'#!/bin/sh\nout="$1"\nshift 2\nexec /usr/bin/g++ -O2 "$@" -o "$out"\n')
compiler=j(core,'/problems/executables?name=dual-cpp&type=compile',auth,'POST',comp.getvalue(),ft='application/zip',expected=(201,))
language=j(core,'/problems/languages',auth,'POST',{'name':'C++','extensions':['cpp'],'entry_point_required':False,'allow_submit':True,'time_factor':1,'compile_exec_hash':compiler['sha256']},expected=(201,))['id']
source=j(core,'/judging/source',team_auth,'POST',src,ft='application/octet-stream',expected=(201,))
print('DUAL_MODERN_FIXTURES',flush=True)

# Set both contest starts to the same wall-clock minute. Trigger both submissions
# concurrently within a minute boundary; correctness never derives from editing verdicts.
start=dt.datetime.now(dt.timezone.utc).replace(second=0,microsecond=0)-dt.timedelta(minutes=2)
date=start.strftime('%Y-%m-%dT%H:%M:%SZ')
doc=f'id: shadow-dual\nshort-name: shadow-dual\nname: Shadow dual\nduration: "05:00:00"\nstart-time: "{date}"\n'
body,ft=multipart([('yaml','contest.yaml',doc.encode())])
cid=str(j(upstream,'/contests',admin,'POST',body,ft=ft,expected=(200,201)))
body,ft=multipart([('zip','sum.zip',pkg.getvalue())])
j(upstream,f'/contests/{cid}/problems',admin,'POST',body,ft=ft)
[up_problem]=j(upstream,f'/contests/{cid}/problems',reader)
up_lang=next(l['id'] for l in j(upstream,f'/contests/{cid}/languages',reader) if 'cpp' in l.get('extensions',[]))
initial=j(upstream,f'/contests/{cid}/scoreboard',reader)
[up_team]=initial['rows']
native_team=str(up_team['team_id'])
j(core,f'/contests/{local}',auth,'PUT',{'external_id':'shadow-dual','name':'Shadow dual','public':True,'start_time':date,'start_time_enabled':True,'end_time':(start+dt.timedelta(hours=5)).isoformat()})
j(core,f'/contests/{local}/lifecycle',auth,'POST',{'action':'activate'})
j(core,f'/contests/{local}/lifecycle',auth,'POST',{'action':'start'})
post,ft=multipart([('problem',None,str(up_problem['id']).encode()),('language',None,str(up_lang).encode()),('code[]','sum.cpp',src)])
while dt.datetime.now(dt.timezone.utc).second > 38:
    time.sleep(.2)
with ThreadPoolExecutor(max_workers=2) as jobs:
 old=jobs.submit(j,upstream,f'/contests/{cid}/submissions',team,'POST',post,ft,(200,201))
 new=jobs.submit(j,core,'/judging/submissions',team_auth,'POST',{'contest_id':local,'problem_id':problem,'language_id':language,'files':[{'name':'sum.cpp','sha256':source['sha256']}]},None,(201,))
 submitted_old=old.result(); submitted_new=new.result()
up_sub=str(submitted_old['id']); local_sub=submitted_new['id']
print('DUAL_PENDING_SUBMISSIONS',up_sub,local_sub,flush=True)
assert j(core,f'/judging/submissions/{local_sub}',auth)['verdict'] is None

base=Path('/shadow') if 'Path' in globals() else pathlib.Path('/shadow')
judge_pwd=next(line.split()[3] for line in (base/'install/domserver/etc/restapi.secret').read_text().splitlines() if line.strip() and not line.startswith('#'))
judgehost=base/'install/judgehost'
rest=judgehost/'etc/restapi.secret'
rest.write_text('default http://127.0.0.1:18080/api judgehost '+judge_pwd+'\n')
os.chown(rest, 1000, 1000)
rest.chmod(0o600)
cfg=os.environ.copy()
cfg.update(DOJ_SERVER_URL='http://127.0.0.1:18081',DOJ_WORKER_TOKEN=worker_token,DOJ_WORKER_ID=worker['id'],
           DOJ_RUNNER_CACHE='/shadow/run/runner-cache',DOJ_ISOLATE='/usr/bin/isolate',DOJ_BOX_ID_BASE='40')
cfg.pop('DOJ_ISOLATE_CG_TIMING',None)
mapping={'external_contest':cid,'submission_ids':{up_sub:local_sub},'team_ids':{native_team:local_team}}
with req(core,f'/contests/{local}/shadow-live',modern,'POST',mapping) as live:
 assert live.headers.get_content_type()=='text/event-stream'
 old=subprocess.Popen(['/bin/sh','-c','echo $$ >/sys/fs/cgroup/native-judging/service/cgroup.procs; exec /usr/bin/busybox su -p -s /bin/sh -c "exec $DJ_NATIVE_JUDGEHOST/bin/judgedaemon" agent'],stdout=(base/'native-judge.log').open('w'),stderr=subprocess.STDOUT)
 new=subprocess.Popen(['/usr/bin/busybox','su','-p','-s','/bin/sh','-c','exec /shadow/domjudge-runner','agent'],env=cfg,stdout=(base/'modern-judge.log').open('w'),stderr=subprocess.STDOUT)
 try:
  deadline=time.monotonic()+115
  while time.monotonic()<deadline:
   assert old.poll() is None and new.poll() is None,(old.poll(),new.poll())
   final=j(core,f'/judging/submissions/{local_sub}',auth)
   old_j=j(upstream,f'/contests/{cid}/judgements',reader)
   found=[e for e in old_j if str(e['submission_id'])==up_sub and e.get('judgement_type_id')]
   if found and final.get('verdict'):break
   time.sleep(1)
  else: raise RuntimeError('both independently computed outcomes not observed in time')
  assert found[-1]['judgement_type_id']=='AC',found
  assert final['verdict']=='AC' and len(final['runs'])==2 and {x['verdict'] for x in final['runs']}=={'AC'},final
  original_runs=j(upstream,f'/contests/{cid}/runs',reader)
  verdicts=[x['judgement_type_id'] for x in original_runs if str(x['judgement_id'])==str(found[-1]['id'])]
  assert verdicts==['AC','AC'],verdicts
  print('DUAL_INDEPENDENT_AC original=AC,AC modern=AC,AC',flush=True)
  [traditional]=j(upstream,f'/contests/{cid}/scoreboard',reader)['rows']
  [modern_board]=j(core,f'/ccs/contests/shadow-dual/scoreboard',auth)['rows']
  tb=traditional['score']; mb=modern_board['score']
  assert traditional['rank']==modern_board['rank']==1 and tb['num_solved']==mb['num_solved']==1 and tb['total_time']==mb['total_time'],(tb,mb)
  print('DUAL_SCORE_PARITY',tb['num_solved'],tb['total_time'],flush=True)
  live.close()
  with req(core,f'/contests/{local}/shadow-live',modern,'POST',mapping) as live:
   kind=''
   for _ in range(100):
    text=live.readline().decode().strip()
    if text.startswith('event:'):kind=text[6:].strip()
    if text.startswith('data:') and kind=='diff':
     diff=json.loads(text[5:].strip())
     assert diff=={'scores':[],'verdicts':[]},diff
     print('DUAL_SHADOW_LIVE_NO_DIFFERENCES',flush=True)
     break
    if text.startswith('data:') and kind in ('error','unavailable'):raise RuntimeError(text)
   else:raise RuntimeError('shadow SSE did not converge')
 finally:
  old.terminate()
  new.terminate()

# Package actual original API bytes after both judgehosts have finished.
old_prefix=f'/contests/{cid}'
native_export=io.BytesIO()
with zipfile.ZipFile(native_export,'w',compression=zipfile.ZIP_DEFLATED) as z:
 for path in ('','groups','organizations','teams','problems','scoreboard'):
  endpoint=old_prefix + (f'/{path}' if path else '')
  with req(upstream,endpoint,admin) as response:
   z.writestr(f'{path or "contest"}.json',response.read())
 with req(upstream,f'{old_prefix}/event-feed?stream=false',admin) as response:
  original_feed=response.read()
 z.writestr('event-feed.ndjson',original_feed)
 with req(upstream,f'{old_prefix}/submissions/{up_sub}/files',admin) as response:
  native_zip=response.read()
 z.writestr(f'submissions/{up_sub}/submission.zip',native_zip)
restored=j(core,'/contests/archive?profile=history&external_id=shadow-dual-imported',auth,
           'POST',native_export.getvalue(),'application/zip',(201,))
assert restored['history']['embedded_sources']==1,restored
local_history=f'/ccs/contests/shadow-dual-imported'
archived_submission=j(core,f'{local_history}/submissions/{up_sub}',auth)
assert archived_submission['id']==up_sub
original_judgement=str(found[-1]['id'])
[active]=j(core,f'{local_history}/judgements',auth)
assert active['id']==original_judgement and active['judgement_type_id']=='AC',active
restored_runs=j(core,f'{local_history}/runs',auth)
assert sorted((str(r['id']),r['ordinal'],r['judgement_type_id']) for r in restored_runs)==sorted(
 (str(r['id']),r['ordinal'],r['judgement_type_id']) for r in original_runs
 if str(r['judgement_id'])==original_judgement)
native_rows=j(upstream,f'{old_prefix}/scoreboard',admin)['rows']
native_row=next(row for row in native_rows if str(row['team_id'])==native_team)
imported_rows=j(core,f'{local_history}/scoreboard',auth)['rows']
imported_score=next(row for row in imported_rows if row['team_id']==archived_submission['team_id'])
assert imported_score['rank']==native_row['rank'] and imported_score['score']==native_row['score'],(imported_score,native_row)
with req(core,f'/contests/{restored["contest_id"]}/archive-history/sources/{up_sub}',auth) as response:
 with zipfile.ZipFile(io.BytesIO(response.read())) as local_zip, zipfile.ZipFile(io.BytesIO(native_zip)) as source_zip:
  assert local_zip.namelist()==source_zip.namelist()
  for name in source_zip.namelist():
   assert local_zip.read(name)==source_zip.read(name)
print('NATIVE_ARCHIVE_IMPORT_ACTUAL_SOURCE_AND_EFFECTIVE_RESULTS_EXACT',flush=True)
