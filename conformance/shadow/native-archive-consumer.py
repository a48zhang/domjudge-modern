"""Prove readback of an untouched modern Archive in an isolated DOMjudge 9.0.2 guest."""
import os, secrets, stat, subprocess
import base64, datetime as dt, io, json, pathlib, sys, time, urllib.error, urllib.request, uuid, zipfile

upstream='http://127.0.0.1:18080/api'
core='http://127.0.0.1:18081/api'
admin=('admin', pathlib.Path('install/domserver/etc/initial_admin_password.secret').read_text().strip())
modern=('admin', pathlib.Path('run/core_admin').read_text().strip())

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

auth=j(core,'/identity/login',method='POST',body={'username':'admin','password':modern[1]})['access_token']
secret=secrets.token_hex(12)
[usr]=j(core,'/identity/users/batch',auth,'POST',{'accounts':[{'username':'archive-team','password':secret,'roles':['team']}]},expected=(201,))
team_auth=j(core,'/identity/login',method='POST',body={'username':'archive-team','password':secret})['access_token']
start=dt.datetime.now(dt.timezone.utc).replace(second=0,microsecond=0)-dt.timedelta(minutes=2)
date=start.strftime('%Y-%m-%dT%H:%M:%SZ')
c=j(core,'/contests',auth,'POST',{'external_id':'archive-portable','name':'Archive portable','public':True,
 'start_time':date,'start_time_enabled':True,'end_time':(start+dt.timedelta(hours=5)).isoformat(),
 'freeze_time':(start+dt.timedelta(hours=4)).isoformat()},expected=(201,))
local=c['id']
problem=j(core,'/problems',auth,'POST',{'external_id':'sum','name':'Sum','visibility':'public'},expected=(201,))['id']
def package(id):
 pkg=io.BytesIO()
 with zipfile.ZipFile(pkg,'w') as z:
  for path,contents in {'problem.yaml':'name: Sum\n','domjudge-problem.ini':f'name = "Sum"\nshort-name = A\nexternalid = {id}\ntimelimit = 2\n','problem_statement/problem.md':'Read two integers and print their sum.',
      'data/sample/01.in':'12 30\n','data/sample/01.ans':'42\n','data/secret/01.in':'2 5\n','data/secret/01.ans':'7\n'}.items(): z.writestr(path,contents)
 return pkg.getvalue()
v=j(core,f'/problems/{problem}/versions',auth,'POST',package(problem),ft='application/zip',expected=(201,))['id']
j(core,f'/problems/{problem}/active-version',auth,'PUT',{'version_id':v})
j(core,f'/contests/{local}/problems',auth,'PUT',{'problem_id':problem,'short_name':'A','color':'#112233'})
team_id=j(core,f'/contests/{local}/teams',auth,'PUT',{'external_id':'demo','name':'Demo Team','user_id':usr['user']['id']})['id']
comp=io.BytesIO()
with zipfile.ZipFile(comp,'w') as z:
 entry=zipfile.ZipInfo('run')
 entry.create_system=3
 entry.external_attr=(stat.S_IFREG|0o755)<<16
 z.writestr(entry,'#!/bin/sh\nout="$1"\nshift 2\nexec /usr/bin/g++ -O2 "$@" -o "$out"\n')
compiler=j(core,'/problems/executables?name=archive-cpp&type=compile',auth,'POST',comp.getvalue(),ft='application/zip',expected=(201,))
language=j(core,'/problems/languages',auth,'POST',{'name':'C++','extensions':['cpp'],'entry_point_required':False,'allow_submit':True,'time_factor':1,'compile_exec_hash':compiler['sha256']},expected=(201,))['id']
j(core,f'/contests/{local}/lifecycle',auth,'POST',{'action':'activate'})
j(core,f'/contests/{local}/lifecycle',auth,'POST',{'action':'start'})
expected_files={'sum.cpp':b'#include "helper.hpp"\nint main(){return answer;}\n','helper.hpp':b'constexpr int answer = 0;\n'}
files=[]
for name,data in expected_files.items():
 blob=j(core,'/judging/source',team_auth,'POST',data,ft='application/octet-stream',expected=(201,))
 files.append({'name':name,'sha256':blob['sha256']})
sub=j(core,'/judging/submissions',team_auth,'POST',{'contest_id':local,'problem_id':problem,'language_id':language,'files':files},expected=(201,))['id']
clar=f'/contests/{local}/clarifications'
question=j(core,clar,team_auth,'POST',{'body':'Archive fixture question','problem_id':problem},expected=(201,))
reply=j(core,clar,auth,'POST',{'body':'Archive fixture private reply','reply_to_id':question['id']},expected=(201,))
notice=j(core,clar,auth,'POST',{'body':'Archive fixture public notice','published':True},expected=(201,))
note=j(core,clar,auth,'POST',{'body':'Archive fixture unpublished note'},expected=(201,))
def assert_clarifications(rows):
 by_id={row['id']:row for row in rows}
 q,r,n=(by_id[x['id']] for x in (question,reply,notice))
 assert q['text']==question['body'] and q['from_team_id']==team_id and not q.get('to_team_id'),q
 assert r['text']==reply['body'] and not r.get('from_team_id') and r['to_team_id']==team_id and r['reply_to_id']==q['id'],r
 assert n['text']==notice['body'] and not n.get('from_team_id') and not n.get('to_team_id'),n
 assert note['id'] not in by_id,by_id
archive=pathlib.Path('/shadow/run/consumer-archive')
archive.mkdir()
with req(core,f'/contests/{local}/archive?include_sources=true',auth) as payload, zipfile.ZipFile(io.BytesIO(payload.read())) as package_zip:
 for entry in package_zip.namelist():
  target=archive / entry
  assert target.resolve().is_relative_to(archive.resolve()), (entry, target.resolve(), archive.resolve())
  target.parent.mkdir(parents=True,exist_ok=True)
  target.write_bytes(package_zip.read(entry))
 source=next(item for item in json.loads(package_zip.read('submissions.json')) if item['id']==sub)
 assert source['files'][0]['href']==f'https://archive.invalid/submissions/{sub}/submission.zip'
 conf=json.loads(package_zip.read('contest.json'))
 assert_clarifications(json.loads(package_zip.read('clarifications.json')))
assert conf['id']=='archive-portable' and conf['scoreboard_freeze_duration']

cfg=j(upstream,'/config',admin); cfg['shadow_mode']=True
j(upstream,'/config',admin,'PUT',cfg)
assert j(upstream,'/config',admin)['shadow_mode'] == 1
doc=f'''id: archive-portable
short-name: archive-portable
name: Archive portable
duration: "05:00:00"
start-time: "{date}"
scoreboard-freeze-duration: "01:00:00"
penalty-time: 20
shadow:
  type: contest-archive
  source: {archive}
'''
body,ft=multipart([('yaml','contest.yaml',doc.encode())])
native=str(j(upstream,'/contests',admin,'POST',body,ft=ft,expected=(200,201)))
cfg=j(upstream,f'/contests/{native}',admin)
cid=str(cfg['cid'])
body,ft=multipart([('zip','sum.zip',package(problem))])
j(upstream,f'/contests/{native}/problems',admin,'POST',body,ft=ft)
assert any(x['id']==problem for x in j(upstream,f'/contests/{native}/problems',admin))
kw=dict(check=True, timeout=45, env={**os.environ,'MYSQL_PWD':pathlib.Path('run/db_admin').read_text().strip()})
sql=f"UPDATE language SET externalid='{uuid.UUID(language)}' WHERE langid='cpp'; UPDATE team SET externalid='{uuid.UUID(team_id)}' WHERE teamid=(SELECT teamid FROM user WHERE username='demo');"
subprocess.run(['mariadb','--no-defaults','--socket=/shadow/run/mariadb.sock','-u','root','domjudge','-e',sql],**kw)
assert any(x['id']==language for x in j(upstream,f'/contests/{native}/languages',admin))
assert any(x['id']==team_id for x in j(upstream,f'/contests/{native}/teams',admin))
print('ARCHIVE_SOURCE_CONFIGURED',flush=True)
command=f'. /shadow/env.sh; unset DATABASE_URL; exec php /shadow/install/domserver/webapp/bin/console import:eventfeed --no-interaction --from-start {int(cid)}'
subprocess.run(['/usr/bin/busybox','su','-p','-s','/bin/sh','-c',command,'agent'],check=True,timeout=100)
with req(upstream,f'/contests/{native}/submissions/{sub}/files',admin) as f, zipfile.ZipFile(io.BytesIO(f.read())) as receiving:
 assert receiving.namelist()==list(expected_files),receiving.namelist()
 for name,data in expected_files.items(): assert receiving.read(name)==data
assert_clarifications(j(upstream,f'/contests/{native}/clarifications',admin))
print('\nNATIVE_ARCHIVE_READBACK_EXACT',flush=True)
print('NATIVE_ARCHIVE_CLARIFICATIONS_EXACT',flush=True)
