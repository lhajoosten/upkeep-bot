"""Replay retained-ref coordination through the real Azure publish CLI (no remote writes)."""
import difflib
import hashlib
import http.server
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import urllib.parse

def check_priority(root, report, manifest, candidate, invocation):
    run, env = invocation
    check = dict(package="widget", lockfile="package-lock.json", baseline="1.0.0",
                 target="1.0.1", cleared=["CVE-2026-1234"], remaining=[])
    scan = dict(scanner_image="sha256:" + "2"*64, planning_report_sha256="3"*64,
                before_sha256="4"*64, after_sha256="5"*64, checks=[check])
    ordinary = candidate("prepared.json")
    path = root / "security.json"
    # Ensure default ordering would put the ordinary update first.
    for index in range(100):
        path.write_text(json.dumps(dict(report, security=scan, update_group=f"security-{index}")))
        security = candidate(path.name)
        if security["report_sha256"] > ordinary["report_sha256"]:
            break
    assert security["report_sha256"] > ordinary["report_sha256"]

    def preview(candidates, **options):
        request = dict(manifest, candidates=candidates, **options)
        (root / "priority.json").write_text(json.dumps(request))
        command = [*run[:3], str(root / "priority.json"), *run[4:]]
        return json.loads(subprocess.check_output(command, env=env))

    default = preview([security, ordinary])
    assert not default["security_first"]
    assert default["candidates"][0]["report_sha256"] == ordinary["report_sha256"]
    result = preview([ordinary, security], security_first=True)
    assert result == preview([security, ordinary], security_first=True)
    assert result["security_first"]
    first, second = result["candidates"]
    assert first["remediation"] and first["selection"] == "selected"
    assert first["report_sha256"] == security["report_sha256"]
    assert not second["remediation"] and second["reason"] == "creation_budget"
    for mismatch in [dict(target="1.0.2"), dict(remaining=check["cleared"])]:
        scan["checks"] = [dict(check, **mismatch)]
        path.write_text(json.dumps(dict(report, security=scan, update_group="mismatch")))
        ignored = preview([ordinary, candidate(path.name)], security_first=True)
        assert not any(row["remediation"] for row in ignored["candidates"])


binary = str(Path(sys.argv[1]).resolve())
bot = '2b311f22-6cf8-409a-8668-680d1e81d3cd'
base = 'b' * 40
repo_id = '00000000-0000-4000-8000-000000000002'
digest = lambda b: hashlib.sha256(b.encode()).hexdigest()
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    before = '{"dependencies":{"widget":"1.0.0"}}\n'
    after = before.replace('1.0.0', '1.0.1')
    (root / 'package.json').write_text(before)
    lock_before = '{"lockfileVersion":3,"packages":{"":{"dependencies":{"widget":"1.0.0"}},"node_modules/widget":{"version":"1.0.0"}}}\n'
    lock_after = lock_before.replace('1.0.0', '1.0.1')
    (root / 'package-lock.json').write_text(lock_before)
    patch = ''.join(difflib.unified_diff(before.splitlines(True), after.splitlines(True), 'a/package.json', 'b/package.json')) + ''.join(difflib.unified_diff(lock_before.splitlines(True), lock_after.splitlines(True), 'a/package-lock.json', 'b/package-lock.json'))
    (root / 'update.patch').write_text(patch)
    report = {'schema_version': 1, 'base_revision': base, 'resolver_image': 'sha256:' + '1'*64,
              'patch_sha256': digest(patch), 'update_group': None,
              'files': {'package.json': {'before': digest(before), 'after': digest(after), 'content': after}, 'package-lock.json': {'before': digest(lock_before), 'after': digest(lock_after), 'content': lock_after}},
              'updates': [{'declaration': {'manifest':'package.json','ecosystem':'npm','name':'widget','group':'dependencies','requirement':'1.0.0','constraint':'1.0.0'},
                           'baseline':'1.0.0','target':'1.0.1','category':'patch','release_notes':None,'lockfile':'package-lock.json','lockfile_only':False}]}
    (root / 'prepared.json').write_text(json.dumps(report))
    (root / 'target.json').write_text(json.dumps({'organization':'fixture','project_id':'00000000-0000-4000-8000-000000000001', 'repository_id':repo_id,'branch':'main','rollout':{'mode':'publish'}}))
    args = ['--target',str(root/'target.json'),'--path',str(root),'--report',str(root/'prepared.json'),'--patch',str(root/'update.patch')]
    draft = json.loads(subprocess.check_output([binary, 'azure-preview', *args], text=True))
    source = draft['pull_request']['sourceRefName']
    assert 'labels' not in draft['pull_request']
    target_file = root / 'target.json'
    target = json.loads(target_file.read_text())
    for invalid in [None, "deps:frontend", [""], [" bad"], ["bad\nlabel"], ["duplicate", "DUPLICATE"]]:
        target_file.write_text(json.dumps({**target, 'labels': invalid}))
        rejected = subprocess.run([binary, 'azure-preview', *args], capture_output=True)
        assert rejected.returncode == 5 and not rejected.stdout
    for names in [[], ["deps:frontend"], ["deps:backend", "dependencies"]]:
        target_file.write_text(json.dumps({**target, 'labels': names}))
        changed = json.loads(subprocess.check_output([binary, 'azure-preview', *args], text=True))
        expected = dict(draft['pull_request'])
        if names:
            expected['labels'] = [{'name': name} for name in names]
        assert changed['pull_request'] == expected
    # Label changes never change the logical branch identity.
    target_file.write_text(json.dumps({**target, 'labels': ['deps:frontend']}))

    report2 = {**report, 'update_group':'second'}
    (root / 'prepared2.json').write_text(json.dumps(report2))
    args2 = ['--target',str(root/'target.json'),'--path',str(root),'--report',str(root/'prepared2.json'),'--patch',str(root/'update.patch')]
    draft2 = json.loads(subprocess.check_output([binary, 'azure-preview', *args2], text=True))
    assert draft2['pull_request']['sourceRefName'] != source
    coord = 'refs/heads/upkeep/coordination/' + digest('refs/heads/main')[:32]
    init = 'a'*40
    initial_file = '{"held":null,"ready":true,"slots":{}}\n'
    initial_marker = 'Upkeep coordination v3: ' + digest(initial_file)
    state = {'refs': {coord:init, 'refs/heads/main':base}, 'commits': {init: {'commitId':init,'parents':[base],'comment':initial_marker,'coord_file':initial_file}}, 'pushes': {coord: {'pushedBy':{'id':bot},'refUpdates':[{'name':coord,'oldObjectId':base,'newObjectId':init}]}}, 'pr':None, 'extra':None, 'counter':0, 'barrier':None, 'pushes_attempted':0, 'ambiguous':False}
    mutex = threading.Lock()
    class Handler(http.server.BaseHTTPRequestHandler):
        def reply(self, value, status=200):
            data=json.dumps(value).encode(); self.send_response(status); self.send_header('Content-Length',str(len(data))); self.end_headers(); self.wfile.write(data)

        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            q = urllib.parse.parse_qs(url.query)
            path = url.path
            if path.endswith('/connectionData'):
                return self.connection_data()
            if path.endswith('/refs'):
                name = 'refs/' + q['filter'][0]
                oid = state['refs'].get(name)
                rows = [{'name': name, 'objectId': oid, 'creator': {'id': bot}}] if oid else []
                return self.reply({'value': rows})
            if path.endswith('/items'):
                return self.get_item(q)
            if path.endswith('/pullrequests'):
                return self.list_pull_requests(q)
            if '/pullrequests/' in path:
                return self.get_pull_request(int(path.rsplit('/', 1)[1]))
            if path.endswith('/pushes'):
                return self.reply({'value': [state['pushes'][q['searchCriteria.refName'][0]]]})
            if '/commits/' in path:
                return self.reply(state['commits'][path.rsplit('/', 1)[1]])
            return self.reply({}, 404)

        def connection_data(self):
            if state.get('swap'):
                state['swap'] = False
                for file in ['target.json', 'prepared.json', 'prepared2.json', 'update.patch']:
                    (root / file).write_text('swapped')
            if state.get('fail_connection'):
                return self.reply({}, 503)
            return self.reply({'authenticatedUser': {'id': bot}})

        def get_item(self, q):
            name = q['path'][0]
            version = q['versionDescriptor.version'][0]
            if name == '/.upkeep-coordination':
                content = state['commits'][version]['coord_file']
            elif name == '/package.json':
                content = after if version == '9' * 40 else before
            else:
                content = lock_after if version == '9' * 40 else lock_before
            return self.reply({'path': name, 'gitObjectType': 'blob', 'content': content})

        def list_pull_requests(self, q):
            requested = q.get('searchCriteria.sourceRefName')
            status = q['searchCriteria.status'][0]
            rows = [
                pr for pr in [state['pr'], state['extra']]
                if pr and (not requested or requested[0] == pr['sourceRefName'])
                and (status == 'all' or pr['status'] == status)
            ]
            return self.reply({'value': rows})

        def get_pull_request(self, request_id):
            pr = next((p for p in [state['pr'], state['extra']]
                       if p and p['pullRequestId'] == request_id), None)
            return self.reply(pr or {}, 200 if pr else 404)

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            path = urllib.parse.urlsplit(self.path).path
            if path.endswith('/refs'):
                name = body[0]['name']
                with mutex:
                    state['refs'][name] = base
                return self.reply({'value': [{'name': name, 'newObjectId': base, 'success': True}]})
            if path.endswith('/pushes'):
                return self.push(body)
            if path.endswith('/pullrequests'):
                state['pr'] = {**body, 'createdBy': {'id': bot}, 'pullRequestId': 17, 'status': 'active',
                               'lastMergeSourceCommit': {'commitId': state['refs'][body['sourceRefName']]}}
                if state.get('fail_after_create'):
                    state['fail_connection'] = True
                return self.reply(state['pr'], 201)
            return self.reply({}, 404)

        def push(self, body):
            update = body['refUpdates'][0]
            name, old = update['name'], update['oldObjectId']
            # Both contenders must see the same unlocked ledger before either can update it.
            if name == coord and state['barrier'] and json.loads(state['commits'][old]['coord_file'])['held'] is None:
                state['barrier'].wait(timeout=10)
            with mutex:
                if name == coord:
                    state['pushes_attempted'] += 1
                if state['refs'].get(name) != old:
                    return self.reply({}, 409)
                state['counter'] += 1
                new = f"{state['counter']:040x}"
                state['refs'][name] = new
                state['commits'][new] = {
                    'commitId': new, 'parents': [old], 'comment': body['commits'][0]['comment'],
                    'push': {'pushedBy': {'id': bot}},
                }
                if name == coord:
                    state['commits'][new]['coord_file'] = body['commits'][0]['changes'][0]['newContent']['content']
                update = {**update, 'newObjectId': new}
                state['pushes'][name] = {'pushedBy': {'id': bot}, 'refUpdates': [update]}
            if name == coord and state['ambiguous']:
                return self.reply({}, 503)
            return self.reply({'commits': [{'commitId': new}], 'refUpdates': [update]}, 201)

        def log_message(self,*args): pass
    with http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler) as server:
        thread=threading.Thread(target=server.serve_forever); thread.start()
        try:
            env={**os.environ,'UPKEEP_AZURE_BOT_ID':bot,'UPKEEP_AZURE_REPOSITORY_ID':repo_id,'UPKEEP_AZURE_TARGET_REF':'refs/heads/main'}
            target=json.loads((root/'target.json').read_text()); target['rollout']['max_active_prs']=1
            (root/'target.json').write_text(json.dumps(target))
            cmd=[binary,'azure-publish',*args,'--replay-port',str(server.server_port)]
            result=subprocess.run(cmd,env=env,capture_output=True,text=True)
            assert result.returncode == 0, result.stderr
            assert json.loads(result.stdout)['result']=='created'
            assert state['pr']['labels'] == [{'name': 'deps:frontend'}]
            target['labels'] = ['deps:backend']
            (root/'target.json').write_text(json.dumps(target))
            replay = subprocess.run(cmd, env=env, capture_output=True, text=True, check=True)
            assert json.loads(replay.stdout)['result'] == 'unchanged'
            assert state['pr']['labels'] == [{'name': 'deps:frontend'}]
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is None
            state['barrier']=threading.Barrier(2)
            from concurrent.futures import ThreadPoolExecutor
            with ThreadPoolExecutor(max_workers=2) as pool:
                results=list(pool.map(lambda _: subprocess.run(cmd,env=env,capture_output=True,text=True),range(2)))
            assert sorted(r.returncode for r in results)==[0,5], [(r.returncode,r.stderr) for r in results]
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is None
            state['barrier']=None
            state['ambiguous']=True
            uncertain=subprocess.run(cmd,env=env,capture_output=True,text=True)
            assert uncertain.returncode==5 and 'outcome unknown' in uncertain.stderr, uncertain.stderr
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is not None
            state['ambiguous']=False
            frozen=subprocess.run(cmd,env=env,capture_output=True,text=True)
            assert frozen.returncode==5 and 'coordination ref held' in frozen.stderr, frozen.stderr
            # Reset the fixture, then race distinct candidates under an automatic cap.
            state['refs']={coord:init,'refs/heads/main':base}
            state['commits']={init:{'commitId':init,'parents':[base],'comment':initial_marker,'coord_file':initial_file}}
            state['pushes']={coord:{'pushedBy':{'id':bot},'refUpdates':[{'name':coord,'oldObjectId':base,'newObjectId':init}]}}
            state['pr']=None
            target=json.loads((root/'target.json').read_text()); target['rollout']['max_active_prs']=1
            (root/'target.json').write_text(json.dumps(target))
            cmd1=[binary,'azure-publish',*args,'--replay-port',str(server.server_port)]
            cmd2=[binary,'azure-publish',*args2,'--replay-port',str(server.server_port)]
            state['barrier']=threading.Barrier(2)
            with ThreadPoolExecutor(max_workers=2) as pool:
                race=list(pool.map(lambda c: subprocess.run(c,env=env,capture_output=True,text=True), [cmd1,cmd2]))
            assert sorted(r.returncode for r in race)==[0,5], [(r.returncode,r.stderr) for r in race]
            state['barrier']=None
            winner = cmd1 if race[0].returncode == 0 else cmd2
            loser = cmd2 if winner is cmd1 else cmd1
            retry=subprocess.run(loser,env=env,capture_output=True,text=True)
            assert retry.returncode==0 and json.loads(retry.stdout)['reason']=='max_active_prs', retry.stderr
            again=subprocess.run(winner,env=env,capture_output=True,text=True)
            assert again.returncode==0 and json.loads(again.stdout)['result']=='unchanged', again.stderr
            target['rollout']['max_active_prs']=0
            (root/'target.json').write_text(json.dumps(target))
            paused=subprocess.run(loser,env=env,capture_output=True,text=True)
            assert paused.returncode==0 and json.loads(paused.stdout)['reason']=='max_active_prs', paused.stderr
            again=subprocess.run(winner,env=env,capture_output=True,text=True)
            assert again.returncode==0 and json.loads(again.stdout)['result']=='unchanged', again.stderr
            # A completed candidate still returns its receipt when another PR fills the cap.
            completed=state['pr']; completed_head=state['refs'][completed['sourceRefName']]
            completed.update(status='completed',mergeStatus='succeeded',lastMergeSourceCommit={'commitId':completed_head},lastMergeCommit={'commitId':'9'*40})
            other_source = draft2['pull_request']['sourceRefName'] if completed['sourceRefName']==source else source
            state['extra']={**completed,'sourceRefName':other_source,'status':'active','pullRequestId':18}
            target['rollout']['max_active_prs']=1
            (root/'target.json').write_text(json.dumps(target))
            receipt=subprocess.run(winner,env=env,capture_output=True,text=True)
            assert receipt.returncode==0 and json.loads(receipt.stdout)['result']=='completed', receipt.stderr
            # Exercise the public fixed-run entry point with a second candidate.
            def reset():
                state['refs']={coord:init,'refs/heads/main':base}
                state['commits']={init:{'commitId':init,'parents':[base],'comment':initial_marker,'coord_file':initial_file}}
                state['pushes']={coord:{'pushedBy':{'id':bot},'refUpdates':[{'name':coord,'oldObjectId':base,'newObjectId':init}]}}
                state['pr']=None; state['extra']=None; state['barrier']=None; state['ambiguous']=False; state['fail_after_create']=False; state['fail_connection']=False; state['swap']=False
            target['rollout']['max_active_prs']=1
            (root/'target.json').write_text(json.dumps(target))
            def candidate(name):
                return {'report':str(root/name), 'report_sha256':digest((root/name).read_text()),
                        'patch':str(root/'update.patch'), 'patch_sha256':digest(patch)}
            manifest={'target':str(root/'target.json'), 'target_sha256':digest((root/'target.json').read_text()),
                      'path':str(root), 'creation_budget':1, 'candidates':[candidate('prepared.json'),candidate('prepared2.json')]}
            (root/'run.json').write_text(json.dumps(manifest))
            run=[binary,'azure-run','--run',str(root/'run.json'),'--replay-port',str(server.server_port)]
            reset(); before_count=state['counter']
            check_priority(root, report, manifest, candidate, (run, env))
            preview=subprocess.run(run,env=env,capture_output=True,text=True)
            assert preview.returncode==0, preview.stderr
            summary=json.loads(preview.stdout)
            assert [c['selection'] for c in summary['candidates']]==['selected','deferred']
            assert state['counter']==before_count
            zero={**manifest,'creation_budget':0}; (root/'zero.json').write_text(json.dumps(zero))
            paused=subprocess.run([binary,'azure-run','--run',str(root/'zero.json'),'--publish','--replay-port',str(server.server_port)],env=env,capture_output=True,text=True)
            assert paused.returncode==0 and state['counter']==before_count, paused.stderr
            state['barrier']=threading.Barrier(2)
            with ThreadPoolExecutor(max_workers=2) as pool:
                overlap=list(pool.map(lambda _: subprocess.run([*run,'--publish'],env=env,capture_output=True,text=True), range(2)))
            assert sorted(r.returncode for r in overlap)==[0,5], [(r.returncode,r.stderr) for r in overlap]
            state['barrier']=None
            retry=subprocess.run([*run,'--publish'],env=env,capture_output=True,text=True)
            assert retry.returncode==0, retry.stderr
            result=json.loads(retry.stdout)
            assert result['candidates'][0]['delivery']['result']=='unchanged'
            assert result['candidates'][1]['reason']=='creation_budget'
            assert state['extra'] is None and state['pr'] is not None
            reset(); state['ambiguous']=True
            uncertain=subprocess.run([*run,'--publish'],env=env,capture_output=True,text=True)
            assert uncertain.returncode==5, uncertain.stderr
            state['ambiguous']=False
            frozen=subprocess.run([*run,'--publish'],env=env,capture_output=True,text=True)
            assert frozen.returncode==5 and state['pr'] is None and state['extra'] is None, frozen.stderr
            # Different reports for the same source identity must not consume two slots.
            duplicate={**report,'resolver_image':'sha256:'+'2'*64}
            (root/'duplicate.json').write_text(json.dumps(duplicate))
            duplicated={**manifest,'candidates':[candidate('prepared.json'),candidate('duplicate.json')]}
            (root/'duplicate-run.json').write_text(json.dumps(duplicated))
            rejected=subprocess.run([binary,'azure-run','--run',str(root/'duplicate-run.json'),'--publish'],env=env,capture_output=True,text=True)
            assert rejected.returncode==5 and 'duplicate Azure run candidate identity' in rejected.stderr, rejected.stderr

            reset()
            originals={f:(root/f).read_text() for f in ['target.json','prepared.json','prepared2.json','update.patch']}
            state['swap']=True
            swapped=subprocess.run([*run,'--publish'],env=env,capture_output=True,text=True)
            assert swapped.returncode==0 and state['pr'] is not None, swapped.stderr
            for file, content in originals.items(): (root/file).write_text(content)
            # Three selected candidates: preserve success, failure, and untouched statuses.
            reset(); report3={**report,'update_group':'third'}
            (root/'prepared3.json').write_text(json.dumps(report3))
            three={**manifest,'creation_budget':3,'candidates':[*manifest['candidates'],candidate('prepared3.json')]}
            (root/'three.json').write_text(json.dumps(three))
            state['fail_after_create']=True
            partial=subprocess.run([binary,'azure-run','--run',str(root/'three.json'),'--publish','--replay-port',str(server.server_port)],env=env,capture_output=True,text=True)
            assert partial.returncode==5, partial.stderr
            assert [c['status'] for c in json.loads(partial.stdout)['candidates']]==['processed','failed','untouched'], partial.stdout
            print('fixed run selection, report-only, zero budget, overlapping replay, retry, ambiguous freeze, input swap and partial summary passed')
        finally:
            server.shutdown(); thread.join()
