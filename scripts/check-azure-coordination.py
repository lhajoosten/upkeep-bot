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
    coord = 'refs/heads/upkeep/coordination/' + digest('refs/heads/main')[:32]
    init = 'a'*40
    state = {'refs': {coord:init, 'refs/heads/main':base}, 'commits': {init: {'commitId':init,'parents':[base],'comment':'Upkeep coordination v1: free'}}, 'pushes': {coord: {'pushedBy':{'id':bot},'refUpdates':[{'name':coord,'newObjectId':init}]}}, 'pr':None, 'counter':0, 'barrier':None, 'pushes_attempted':0, 'ambiguous':False}
    mutex = threading.Lock()
    class Handler(http.server.BaseHTTPRequestHandler):
        def reply(self, value, status=200):
            data=json.dumps(value).encode(); self.send_response(status); self.send_header('Content-Length',str(len(data))); self.end_headers(); self.wfile.write(data)
        def do_GET(self):
            url=urllib.parse.urlsplit(self.path); q=urllib.parse.parse_qs(url.query); path=url.path
            if path.endswith('/connectionData'): return self.reply({'authenticatedUser':{'id':bot}})
            if path.endswith('/refs'):
                name='refs/'+q['filter'][0]; oid=state['refs'].get(name)
                return self.reply({'value':[{'name':name,'objectId':oid,'creator':{'id':bot}}] if oid else []})
            if path.endswith('/items'):
                name=q['path'][0]; return self.reply({'path':name,'gitObjectType':'blob','content':before if name == '/package.json' else lock_before})
            if path.endswith('/pullrequests'): return self.reply({'value':[state['pr']] if state['pr'] else []})
            if path.endswith('/pushes'): return self.reply({'value':[state['pushes'][q['searchCriteria.refName'][0]]]})
            if '/commits/' in path: return self.reply(state['commits'][path.rsplit('/',1)[1]])
            return self.reply({},404)
        def do_POST(self):
            body=json.loads(self.rfile.read(int(self.headers['Content-Length']))); path=urllib.parse.urlsplit(self.path).path
            if path.endswith('/refs'):
                with mutex: state['refs'][source]=base
                return self.reply({'value':[{'name':source,'newObjectId':base,'success':True}]})
            if path.endswith('/pushes'):
                update=body['refUpdates'][0]; name=update['name']; old=update['oldObjectId']
                if name == coord and state['barrier'] and body['commits'][0]['comment'].startswith('Upkeep coordination v1: held'):
                    state['barrier'].wait(timeout=10)
                with mutex:
                    if name == coord: state['pushes_attempted']+=1
                    if state['refs'].get(name) != old: return self.reply({},409)
                    state['counter']+=1; new=f"{state['counter']:040x}"
                    state['refs'][name]=new
                    state['commits'][new]={'commitId':new,'parents':[old],'comment':body['commits'][0]['comment']}
                    update={**update,'newObjectId':new}
                    state['pushes'][name]={'pushedBy':{'id':bot},'refUpdates':[update]}
                if name == coord and state['ambiguous']:
                    return self.reply({},503)
                return self.reply({'commits':[{'commitId':new}],'refUpdates':[update]},201)
            if path.endswith('/pullrequests'):
                state['pr']={**body,'createdBy':{'id':bot},'pullRequestId':17,'status':'active'}
                return self.reply(state['pr'],201)
            return self.reply({},404)
        def log_message(self,*args): pass
    with http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler) as server:
        thread=threading.Thread(target=server.serve_forever); thread.start()
        try:
            env={**os.environ,'UPKEEP_AZURE_BOT_ID':bot,'UPKEEP_AZURE_REPOSITORY_ID':repo_id,'UPKEEP_AZURE_TARGET_REF':'refs/heads/main'}
            cmd=[binary,'azure-publish',*args,'--coordinate','--replay-port',str(server.server_port)]
            result=subprocess.run(cmd,env=env,capture_output=True,text=True)
            assert result.returncode == 0, result.stderr
            assert json.loads(result.stdout)['result']=='created'
            assert state['commits'][state['refs'][coord]]['comment']=='Upkeep coordination v1: free'
            state['barrier']=threading.Barrier(2)
            from concurrent.futures import ThreadPoolExecutor
            with ThreadPoolExecutor(max_workers=2) as pool:
                results=list(pool.map(lambda _: subprocess.run(cmd,env=env,capture_output=True,text=True),range(2)))
            assert sorted(r.returncode for r in results)==[0,5], [(r.returncode,r.stderr) for r in results]
            assert state['pushes_attempted']==5, state['pushes_attempted']
            assert state['commits'][state['refs'][coord]]['comment']=='Upkeep coordination v1: free'
            state['barrier']=None
            state['ambiguous']=True
            uncertain=subprocess.run(cmd,env=env,capture_output=True,text=True)
            assert uncertain.returncode==5 and 'outcome unknown' in uncertain.stderr, uncertain.stderr
            assert state['commits'][state['refs'][coord]]['comment'].startswith('Upkeep coordination v1: held ')
            state['ambiguous']=False
            frozen=subprocess.run(cmd,env=env,capture_output=True,text=True)
            assert frozen.returncode==5 and 'coordination ref held' in frozen.stderr, frozen.stderr
            print('coordination acquire/release, CAS contention, and ambiguous-write freeze passed')
        finally:
            server.shutdown(); thread.join()
