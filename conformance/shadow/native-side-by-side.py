import base64, datetime as dt, io, json, pathlib, sys, time, urllib.error, urllib.request, uuid, zipfile

upstream='http://127.0.0.1:18080/api'
core='http://127.0.0.1:18081/api'
admin=('admin', pathlib.Path('install/domserver/etc/initial_admin_password.secret').read_text().strip())
reader=('shadow_fixture_reader', pathlib.Path('run/reader').read_text().strip())
modern=('admin', pathlib.Path('run/core_admin').read_text().strip())
team=('demo','demo')

def req(base,path,auth=None,method='GET',body=None,ft=None,expected=(200,)):
    h={'Accept':'application/json'}
    if auth: h['Authorization']='Basic '+base64.b64encode((':'.join(auth)).encode()).decode()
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

cs=j(upstream,'/contests',admin)
print('UPSTREAM_NATIVE_CONTESTS',len(cs),flush=True)
with req(upstream,'/users',admin,'POST',{'username':reader[0],'password':reader[1],'name':'Shadow imported read-only fixture','roles':['api_reader']},expected=(201,)) as r:
    assert r.status==201
u=j(upstream,'/users',reader)
assert any(x.get('username')==reader[0] for x in u)
now=dt.datetime.now(dt.timezone.utc)
date=(now-dt.timedelta(minutes=42)).strftime('%Y-%m-%dT%H:%M:%SZ')
doc=f'id: shadow-fixture\nshort-name: shadow-fixture\nname: Shadow fixture\nduration: "05:00:00"\nstart-time: "{date}"\n'
data,ft=multipart([('yaml','contest.yaml',doc.encode())])
with req(upstream,'/contests',reader,'POST',data,ft=ft,expected=(403,)) as r:
    print('UPSTREAM_SCOPED_API_READER',r.status,'mutation denied',flush=True)
cid=str(j(upstream,'/contests',admin,'POST',data,ft=ft,expected=(200,201)))
print('UPSTREAM_NATIVE_CREATED_CONTEST',cid,flush=True)

board=j(upstream,f'/contests/{cid}/scoreboard',reader)
assert len(board['rows'])==1, board
row=board['rows'][0]
teamid=row['team_id']
assert row['score']['num_solved']==0
print('UPSTREAM_REAL_SCOREBOARD',row['rank'],row['score']['num_solved'],flush=True)

with req(upstream,f'/contests/{cid}/event-feed?strict=1',reader) as stream:
    assert stream.headers.get_content_type()=='application/x-ndjson',stream.headers
    objects={}
    for _ in range(400):
        line=stream.readline()
        if not line: break
        if not line.strip(): break
        event=json.loads(line)
        objects[event['type']]=event
        if 'contest' in objects and 'teams' in objects: break
    assert objects['contest']['id'] is None,objects.keys()
    assert objects['contest']['data']['id']==cid
    assert 'teams' in objects
    print('UPSTREAM_STRICT_FEED',sorted(objects),flush=True)

# A deliberately different staged modern fixture is sufficient to establish
# real transport and score reconciliation; it does not establish judge parity.
local='10000000-0000-7000-8000-000000000002'
body={'external_contest':cid,'submission_ids':{},'team_ids':{teamid:'10000000-0000-7000-8000-000000000004'}}
with req(core,f'/contests/{local}/shadow-live',modern,'POST',body) as stream:
    assert stream.headers.get_content_type()=='text/event-stream',stream.headers
    kind=None
    changed=False
    for i in range(80):
        line=stream.readline().decode().rstrip('\r\n')
        if line.startswith('event:'): kind=line[6:].strip()
        if not line.startswith('data:'): continue
        if kind in ('error','unavailable'):
            raise RuntimeError(f'live {kind}: '+line[5:].strip())
        if kind!='diff': continue
        result=json.loads(line[5:].strip())
        assert result['verdicts']==[],result
        if changed:
            assert result['scores']==[],result
            print('SHADOW_REAL_UPSTREAM_MATCH native=0/0 comparison=0/0 same_stream',flush=True)
            break
        assert len(result['scores'])==1,result
        score=result['scores'][0]
        assert score['external_rank']==score['local_rank']==1 and score['external_solved']==0 and score['local_solved']==1,score
        assert score['external_penalty']==0 and score['local_penalty']==42,score
        print('SHADOW_REAL_UPSTREAM_DIFF native=0/0 comparison=1/42',flush=True)
        with req(core,'/judging/submissions/10000000-0000-7000-8000-000000000008/validity',modern,'PATCH',{'valid':False},expected=(204,)):
            changed=True
    else: raise AssertionError('did not see expected diff and match')
