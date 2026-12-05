"""Exercise the assembled API against a disposable, migrated PostgreSQL database."""
import json
import os
import urllib.error
import urllib.request
from uuid import uuid4

base = os.environ.get('DJ_SMOKE_BASE', 'http://127.0.0.1:9000')
password = os.environ['DJ_SMOKE_ADMIN_PASSWORD']


def request(path, method='GET', data=None, bearer=None, status=200):
    headers = {}
    if data is not None:
        headers['Content-Type'] = 'application/json'
        data = json.dumps(data).encode()
    if bearer:
        headers['Authorization'] = f'Bearer {bearer}'
    req = urllib.request.Request(base + path, data, headers, method=method)
    try:
        resp = urllib.request.urlopen(req, timeout=10)
    except urllib.error.HTTPError as e:
        resp = e
    with resp:
        body = resp.read()
        assert resp.status == status, (method, path, resp.status, status, body)
        return json.loads(body) if body else None


request('/healthz', status=204)
features = request('/api/capabilities')
assert set(features) == {'cds', 'printing', 'registration'}, features
token = request('/api/identity/login', 'POST',
                {'username': 'smoke-admin', 'password': password})['access_token']
actor = request('/api/identity/me', bearer=token)
assert actor['user_id'] and 'admin' in actor['roles'], actor
suffix = uuid4().hex[:10]
contest = {'external_id': 'smoke-' + suffix, 'name': 'Smoke contest', 'public': True}
request('/api/contests', 'POST', contest, status=401)
created = request('/api/contests', 'POST', contest, token, 201)
cid = created['id']
request(f'/api/contests/{cid}/lifecycle', 'POST', {'action': 'activate'}, token)
assert request(f'/api/contests/{cid}')['lifecycle'] == 'active'
problem = {'external_id': 'sum-' + suffix, 'name': 'Sum', 'visibility': 'public'}
p = request('/api/problems', 'POST', problem, token, 201)
assert request(f"/api/problems/{p['id']}")['name'] == 'Sum'

req = urllib.request.Request(base + f"/api/contests/{contest['external_id']}/event-feed",
                             headers={'Authorization': f'Bearer {token}'})
with urllib.request.urlopen(req, timeout=10) as feed:
    assert feed.headers['Content-Type'].startswith('application/x-ndjson')
    event = json.loads(feed.readline())
    assert event['type'] == 'contests' and 'token' in event
print('Passed: health, capability flags, admin login, anonymous write rejection, contest lifecycle, problem metadata, and NDJSON response.')

if os.environ.get('DJ_SMOKE_S3') == '1':
    import io
    import zipfile

    package = io.BytesIO()
    with zipfile.ZipFile(package, 'w') as archive:
        for path, data in {
            'problem.yaml': 'name: Sum\n',
            'problem_statement/problem.md': 'Add two integers.',
            'data/sample/01.in': '1 2\n',
            'data/sample/01.ans': '3\n',
            'data/secret/01.in': '2 5\n',
            'data/secret/01.ans': '7\n',
        }.items():
            archive.writestr(path, data)
    problem_url = base + f"/api/problems/{p['id']}"
    upload = urllib.request.Request(problem_url + '/versions', package.getvalue(),
                                    {'Authorization': f'Bearer {token}', 'Content-Type': 'application/zip'})
    with urllib.request.urlopen(upload, timeout=20) as result:
        assert result.status == 201
        version = json.load(result)
    request(f"/api/problems/{p['id']}/active-version", 'PUT', {'version_id': version['id']}, token)
    with urllib.request.urlopen(problem_url + '/samples.zip', timeout=20) as result:
        with zipfile.ZipFile(io.BytesIO(result.read())) as samples:
            candidate = next(n for n in samples.namelist() if n.endswith('01.ans'))
            assert samples.read(candidate) == b'3\n'
    print('Passed: problem ZIP uploaded to S3, activated through PostgreSQL, and public sample downloaded.')

    if script := os.environ.get('DJ_NATIVE_SUBMIT_PY'):
        import pathlib
        import re
        import secrets
        import subprocess
        import sys
        import tempfile
        from urllib.parse import urlparse

        username = 'cli-' + suffix
        user_password = secrets.token_urlsafe(18)
        [participant] = request('/api/identity/users/batch', 'POST', {'accounts': [
            {'username': username, 'password': user_password, 'roles': ['team']}
        ]}, token, 201)
        request(f'/api/contests/{cid}/problems', 'PUT', {'problem_id': p['id'], 'short_name': 'A'}, token)
        request(f'/api/contests/{cid}/teams', 'PUT', {'external_id': username, 'name': 'Native CLI fixture',
                                                   'user_id': participant['user']['id']}, token)
        fixture = pathlib.Path(__file__).resolve().parent.parent / 'web/tests/fixtures/compiler.zip'
        c = urllib.request.Request(base + f'/api/problems/executables?name=cli-{suffix}&type=compile',
                                   fixture.read_bytes(),
                                   {'Authorization': f'Bearer {token}', 'Content-Type': 'application/zip'})
        with urllib.request.urlopen(c, timeout=15) as response:
            compiler = json.load(response)
        language = 'cli-' + suffix
        request('/api/problems/languages', 'POST',
                {'name': 'C++ CLI ' + suffix, 'extensions': [language], 'entry_point_required': False,
                 'allow_submit': True, 'time_factor': 1, 'compile_exec_hash': compiler['sha256']}, token, 201)
        request(f'/api/contests/{cid}/lifecycle', 'POST', {'action': 'start'}, token)
        with tempfile.TemporaryDirectory() as temp:
            here = pathlib.Path(temp)
            netrc = here / 'netrc'
            netrc.write_text(f'machine {urlparse(base).hostname} login {username} password {user_password}\n',
                             encoding='utf-8')
            netrc.chmod(0o600)
            (here / 'sum.cpp').write_text('int main(){return 0;}\n', encoding='utf-8')
            (here / 'helper.hpp').write_text('// companion file\n', encoding='utf-8')
            cli = subprocess.run([sys.executable, str(pathlib.Path(script).resolve()), '-u', base,
                                  '-c', contest['external_id'], '-p', 'A', '-l', language,
                                  '-q', '-y', 'sum.cpp', 'helper.hpp'], cwd=here,
                                 env={**os.environ, 'NETRC': str(netrc)},
                                 capture_output=True, text=True, timeout=30)
            assert cli.returncode == 0, (cli.stdout, cli.stderr)
            sid = re.search(r'Submission received: id = s([0-9a-f-]+)', cli.stdout).group(1)
        contestant_token = request('/api/identity/login', 'POST',
                                   {'username': username, 'password': user_password})['access_token']
        submitted = request(f'/api/judging/submissions/{sid}', bearer=contestant_token)
        filenames = [item['name'] for item in submitted['files_manifest']]
        assert filenames == ['sum.cpp', 'helper.hpp'], filenames
        print('Passed: original DOMjudge 9.0.2 submit client discovers the contest and persists two ordered source files.')
        def export_archive(include_sources):
            query = '?include_sources=true' if include_sources else ''
            req = urllib.request.Request(base + f'/api/contests/{cid}/archive' + query,
                                         headers={'Authorization': f'Bearer {token}'})
            with urllib.request.urlopen(req, timeout=20) as resp:
                assert resp.headers['Cache-Control'] == 'private, no-store'
                return zipfile.ZipFile(io.BytesIO(resp.read()))

        entry = f'submissions/{sid}/submission.zip'
        with export_archive(False) as snapshot:
            assert entry not in snapshot.namelist()
        with export_archive(True) as snapshot:
            records = json.loads(snapshot.read('submissions.json'))
            source = next(r for r in records if r['id'] == sid)
            assert source['files'] == [{'href': 'https://archive.invalid/' + entry, 'filename': 'submission.zip', 'mime': 'application/zip'}]
            with zipfile.ZipFile(io.BytesIO(snapshot.read(entry))) as source_zip:
                assert source_zip.namelist() == ['sum.cpp', 'helper.hpp']
                assert source_zip.read('sum.cpp') == b'int main(){return 0;}\n'
                assert source_zip.read('helper.hpp') == b'// companion file\n'
        print('Passed: opted-in archive preserves native submission names/order/bytes from S3; default omits sources.')
