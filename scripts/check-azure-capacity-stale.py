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
    report2 = {**report, 'update_group':'second'}
    (root / 'prepared2.json').write_text(json.dumps(report2))
    args2 = ['--target',str(root/'target.json'),'--path',str(root),'--report',str(root/'prepared2.json'),'--patch',str(root/'update.patch')]
    draft2 = json.loads(subprocess.check_output([binary, 'azure-preview', *args2], text=True))
    assert draft2['pull_request']['sourceRefName'] != source
    coord = 'refs/heads/upkeep/coordination/' + digest('refs/heads/main')[:32]
    init = 'a' * 40
    initial_file = '{"held":null,"ready":true,"slots":{}}\n'
    initial_marker = 'Upkeep coordination v3: ' + digest(initial_file)
    old_base = 'd' * 40
    old_source = 'e' * 40

    def pr_row(name, id, **fields):
        return {
            'sourceRefName': name, 'targetRefName': 'refs/heads/main',
            'createdBy': {'id': bot}, 'pullRequestId': id, 'status': 'active',
            **fields,
        }

    def reset():
        return {'refs': {coord: init, 'refs/heads/main': base},
                'commits': {init: {'commitId': init, 'parents': [base],
                                   'comment': initial_marker, 'coord_file':initial_file}},
                'pushes': {coord: {'pushedBy': {'id': bot}, 'refUpdates': [
                    {'name': coord, 'oldObjectId': base, 'newObjectId': init}]}},
                'prs': [], 'posts': [], 'count_lists': 0, 'counter': 0,
                'count_visibility': None, 'count_header': None,
                'delay_create': False, 'complete_on_create': False, 'advance_on_pending': False, 'pending': None}

    state = reset()
    mutex = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        def reply(self, value, status=200, continuation=None):
            data = json.dumps(value).encode()
            self.send_response(status)
            self.send_header('Content-Length', str(len(data)))
            if continuation:
                self.send_header('x-ms-continuationtoken', continuation)
            self.end_headers()
            self.wfile.write(data)

        def do_GET(self):
            url = urllib.parse.urlsplit(self.path)
            query = urllib.parse.parse_qs(url.query)
            path = url.path.rsplit('/', 1)[1]
            if path == 'connectionData':
                return self.reply({'authenticatedUser': {'id': bot}})
            if path == 'refs':
                name = 'refs/' + query['filter'][0]
                oid = state['refs'].get(name)
                return self.reply({'value': [{'name': name, 'objectId': oid,
                                              'creator': {'id': bot}}] if oid else []})
            if path == 'items':
                return self.get_item(query)
            if path == 'pullrequests':
                return self.list_pull_requests(query)
            if '/pullrequests/' in url.path:
                return self.get_pull_request(path)
            if path == 'pushes':
                return self.reply({'value': [state['pushes'][query['searchCriteria.refName'][0]]]})
            if '/commits/' in url.path:
                return self.reply(state['commits'][path])
            return self.reply({}, 404)

        def get_item(self, query):
            file_name = query['path'][0]
            if file_name == '/.upkeep-coordination':
                contents = state['commits'][query['versionDescriptor.version'][0]]['coord_file']
                return self.reply({'path': file_name, 'gitObjectType': 'blob', 'content': contents})
            merged = query['versionDescriptor.version'][0] == '9' * 40
            if file_name == '/package.json':
                content = after if merged else before
            else:
                content = lock_after if merged else lock_before
            return self.reply({'path': file_name, 'gitObjectType': 'blob',
                               'content': content})

        def get_pull_request(self, path):
            pr = next((row for row in state['prs']
                       if str(row['pullRequestId']) == path), None)
            return self.reply(state.get('detail', pr or {}), 200 if pr else 404)

        def list_pull_requests(self, query):
            asked = query.get('searchCriteria.sourceRefName', [None])[0]
            status = query['searchCriteria.status'][0]
            target_ref = query.get('searchCriteria.targetRefName', [None])[0]
            creator = query.get('searchCriteria.creatorId', [None])[0]
            rows = state['prs']
            continuation = None
            if asked is None:
                assert status == 'active' and target_ref == 'refs/heads/main'
                state['count_lists'] += 1
                continuation = state['count_header']
                if state['count_visibility'] is not None:
                    rows = state['count_visibility']

            def matches(row):
                return (
                    (asked is None or asked == row['sourceRefName'])
                    and (status == 'all' or row['status'] == status)
                    and (target_ref is None or row['targetRefName'] == target_ref)
                    and (creator is None or row['createdBy']['id'].lower() == creator.lower())
                )

            subset = [row for row in rows if matches(row)]
            skip = int(query.get('$skip', [0])[0])
            top = int(query.get('$top', [101])[0])
            return self.reply({'value': subset[skip:skip + top]},
                              continuation=continuation)

        def do_POST(self):
            body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
            path = urllib.parse.urlsplit(self.path).path.rsplit('/', 1)[1]
            with mutex:
                state.setdefault('attempts', []).append(path)
                if path == 'refs':
                    name = body[0]['name']
                    if name in state['refs']:
                        return self.reply({'value': [{'name': name, 'success': False}]}, 200)
                    state['refs'][name] = base
                    state['posts'].append(('source-ref', name))
                    return self.reply({'value': [{'name': name, 'newObjectId': base,
                                                  'success': True}]})
                if path == 'pushes':
                    return self.push(body)
                if path == 'pullrequests':
                    return self.create_pull_request(body)
            return self.reply({}, 404)

        def push(self, body):
            update = body['refUpdates'][0]
            name, old = update['name'], update['oldObjectId']
            if state['refs'].get(name) != old:
                return self.reply({}, 409)
            state['counter'] += 1
            new = f"{state['counter']:040x}"
            state['refs'][name] = new
            mark = body['commits'][0]['comment']
            state['commits'][new] = {'commitId': new, 'parents': [old],
                                     'comment': mark, 'push': {'pushedBy': {'id': bot}}}
            if body['commits'][0]['changes'][0]['item']['path'] == '/.upkeep-coordination':
                state['commits'][new]['coord_file'] = body['commits'][0]['changes'][0]['newContent']['content']
                ledger = json.loads(state['commits'][new]['coord_file'])
                if state['advance_on_pending'] and None in ledger['slots'].values():
                    state['refs']['refs/heads/main'] = 'c' * 40
                    state['advance_on_pending'] = False
            update = {**update, 'newObjectId': new}
            state['pushes'][name] = {'pushedBy': {'id': bot}, 'refUpdates': [update]}
            state['posts'].append(('coord' if name == coord else 'source-push', mark))
            return self.reply({'commits': [{'commitId': new}],
                               'refUpdates': [update]}, state.get('push_status', 201))

        def create_pull_request(self, body):
            name = body['sourceRefName']
            pr = pr_row(name, 2000 + len(state['prs']), **body,
                        lastMergeSourceCommit={'commitId': state['refs'][name]})
            state['posts'].append(('pr', name))
            if state['delay_create']:
                state['pending'] = pr
                return self.reply({}, 503)
            if state['complete_on_create']:
                pr.update(
                    status='completed',
                    mergeStatus='succeeded',
                    lastMergeSourceCommit={'commitId': state['refs'][name]},
                    lastMergeCommit={'commitId': '9' * 40},
                )
            state['prs'].append(pr)
            return self.reply(pr, 201)

        def log_message(self, *_args):
            pass

    def set_limit(limit):
        target = json.loads((root / 'target.json').read_text())
        if limit is None:
            target['rollout'].pop('max_active_prs', None)
        else:
            target['rollout']['max_active_prs'] = limit
        (root / 'target.json').write_text(json.dumps(target))

    env = {**os.environ, 'UPKEEP_AZURE_BOT_ID': bot,
           'UPKEEP_AZURE_REPOSITORY_ID': repo_id, 'UPKEEP_AZURE_TARGET_REF': 'refs/heads/main'}
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()

        def publish(first=True):
            command = [binary, 'azure-publish', *(args if first else args2),
                       '--replay-port', str(server.server_port)]
            result = subprocess.run(command, env=env, capture_output=True, text=True)
            return result.returncode, json.loads(result.stdout) if result.stdout else result.stderr.strip()

        try:
            # A revalidated candidate sees the existing bot PR without changing it,
            # whether the old candidate had a different base or only a different patch.
            for prior_base in (old_base, base):
                for limit in (None, 0):
                    set_limit(limit)
                    prior_digest = '2' * 64
                    marker = f'Upkeep dependency update\n\nBase: {prior_base}\nPatch-SHA256: {prior_digest}'
                    state['refs'][source] = old_source
                    state['commits'][old_source] = {'commitId': old_source, 'parents': [prior_base], 'comment': marker}
                    state['pushes'][source] = {'pushedBy': {'id': bot}, 'refUpdates': [{'name': source, 'newObjectId': old_source}]}
                    state['prs'] = [pr_row(source, 17, lastMergeSourceCommit={'commitId': old_source})]
                    result = publish()
                    assert result[0] == 0 and result[1]['reason'] == 'changed_candidate', result
                    assert (result[1]['source_head'], result[1]['previous_base'], result[1]['previous_patch_sha256']) == (old_source, prior_base, prior_digest), result
                    assert not any(kind != 'coord' for kind, _ in state['posts'])
                    if limit is not None:
                        ledger = json.loads(state['commits'][state['refs'][coord]]['coord_file'])
                        assert ledger['held'] is None and ledger['slots'][source] == 17, ledger
                    state.clear(); state.update(reset())

            # Foreign source pushes and abandoned proposals are never treated as
            # evidence for replacement, and do not cause source or PR writes.
            set_limit(None)
            state['refs'][source] = old_source
            state['commits'][old_source] = {'commitId': old_source, 'parents': [old_base], 'comment': f'Upkeep dependency update\n\nBase: {old_base}\nPatch-SHA256: {"2" * 64}'}
            state['pushes'][source] = {'pushedBy': {'id': 'foreign'}, 'refUpdates': [{'name': source, 'newObjectId': old_source}]}
            state['prs'] = [pr_row(source, 17, lastMergeSourceCommit={'commitId': old_source})]
            foreign = publish()
            assert foreign[0] == 5 and not state['posts'], foreign
            state['pushes'][source]['pushedBy']['id'] = bot
            # The direct lookup can disagree with an otherwise valid history and
            # active list. Never defer as a verified candidate or update the PR.
            for field, value in [
                ('pullRequestId', 18), ('sourceRefName', 'refs/heads/another'),
                ('targetRefName', 'refs/heads/release'), ('status', 'completed'),
                ('createdBy', {'id': 'foreign'}), ('forkSource', {'repository': {'id': 'foreign'}}),
            ]:
                state['detail'] = {**state['prs'][0], field: value}
                refused = publish()
                assert refused[0] == 5 and 'Azure active PR identity changed' in refused[1], (field, refused)
                assert not state.get('attempts'), state.get('attempts')
            del state['detail']
            for field, value in [('createdBy', {'id': 'foreign'}), ('forkSource', {'repository': {'id': 'foreign'}}),
                                 ('lastMergeSourceCommit', {'commitId': 'f' * 40})]:
                original = state['prs'][0].get(field)
                state['prs'][0][field] = value
                refused = publish()
                assert refused[0] == 5 and not state['posts'], (field, refused)
                if original is None:
                    del state['prs'][0][field]
                else:
                    state['prs'][0][field] = original
            state['prs'][0]['status'] = 'abandoned'
            abandoned = publish()
            assert abandoned[0] == 5 and 'abandoned' in abandoned[1] and not state['posts'], abandoned
            state.clear(); state.update(reset())

            # The file can hold 100 entries while the commit comment stays short.
            set_limit(100)
            slots = {'refs/heads/upkeep/' + f'{i:032x}': i for i in range(1, 101)}
            contents = json.dumps({'held':None, 'ready':True, 'slots':slots}, separators=(',', ':')) + '\n'
            state['commits'][init].update(coord_file=contents, comment='Upkeep coordination v3: ' + digest(contents))
            state['prs'] = [pr_row(name, ident) for name, ident in slots.items()]
            full = publish()
            assert full[0] == 0 and full[1]['reason'] == 'max_active_prs', full
            assert len(state['commits'][state['refs'][coord]]['comment']) < 100
            state.clear(); state.update(reset())

            # Tampering with the file without matching its commit digest freezes before writes.
            state['commits'][init]['coord_file'] += ' '
            tampered = publish()
            assert tampered[0] == 5 and not state['posts'], tampered
            state.clear(); state.update(reset())

            # A definitively stale base returns an error and releases the lock.
            set_limit(1)
            state['refs']['refs/heads/main'] = 'c' * 40
            stale_base = publish()
            assert stale_base[0] == 5 and 'base advanced' in stale_base[1], stale_base
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is None
            assert not any(kind == 'pr' for kind, _ in state['posts'])
            state.clear(); state.update(reset())

            # The base moves after pending reservation but before PR creation.
            state['advance_on_pending'] = True
            moved = publish()
            assert moved[0] == 5 and 'base or source changed before PR creation' in moved[1], moved
            ledger = json.loads(state['commits'][state['refs'][coord]]['coord_file'])
            assert ledger['held'] is None and ledger['slots'] == {}, ledger
            assert not any(kind == 'pr' for kind, _ in state['posts'])
            state.clear(); state.update(reset())

            # The PR may complete after a successful create and before the history read.
            state['complete_on_create'] = True
            completed_race = publish()
            assert completed_race[0] == 0 and completed_race[1]['result'] == 'completed', completed_race
            ledger = json.loads(state['commits'][state['refs'][coord]]['coord_file'])
            assert ledger['held'] is None and ledger['slots'][source] == completed_race[1]['pull_request_id'], ledger
            state.clear(); state.update(reset())

            # A legacy empty marker does not attest an inventory for a capped rollout.
            set_limit(1)
            state['commits'][init]['comment'] = 'Upkeep coordination v1: free'
            legacy = publish()
            assert legacy[0] == 5 and 'invalid coordination ownership or marker' in legacy[1], legacy
            assert state['posts'] == []
            state.clear(); state.update(reset())
            state['commits'][init]['coord_file'] = '{"held":null,"ready":false,"slots":{}}\n'
            state['commits'][init]['comment'] = 'Upkeep coordination v3: ' + digest(state['commits'][init]['coord_file'])
            unattested = publish()
            assert unattested[0] == 5 and 'verified coordination ledger' in unattested[1], unattested
            assert state['posts'] == []
            state.clear(); state.update(reset())

            # The earlier same-source version was completed and its branch deleted.
            # Only the target-wide active list still shows its old status.
            set_limit(0)
            state['commits'][old_source] = {
                'commitId': old_source, 'parents': [old_base],
                'comment': f"Upkeep dependency update\n\nBase: {old_base}\nPatch-SHA256: {digest('old patch')}"}
            state['prs'] = [pr_row(source, 1, status='completed',
                                   mergeStatus='succeeded',
                                   lastMergeSourceCommit={'commitId': old_source},
                                   lastMergeCommit={'commitId': base})]
            state['count_visibility'] = [pr_row(source, 1)]
            zero = publish()
            zero_posts = [x for x in state['posts'] if x[0] != 'coord']
            assert zero[0] == 0 and zero[1]['reason'] == 'max_active_prs' and not zero_posts, (zero, zero_posts)

            # A creates and confirms with source-specific reads, before B acquires.
            # B's target-wide list still precedes A's creation.
            state.clear()
            state.update(reset())
            set_limit(1)
            first_result = publish()
            assert first_result[0] == 0 and first_result[1]['result'] == 'created', first_result
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is None
            # The same author, source ref, and commit do not prove a same-repository PR.
            state['prs'][0]['forkSource'] = {'repository': {'id': 'foreign'}}
            prior_writes = list(state['posts'])
            set_limit(None)
            forked_retry = publish()
            assert forked_retry[0] == 5 and 'history includes a fork' in forked_retry[1], forked_retry
            assert state['posts'] == prior_writes, state['posts']
            del state['prs'][0]['forkSource']
            set_limit(1)
            state['count_visibility'] = []
            second_result = publish(False)
            active = len([row for row in state['prs'] if row['status'] == 'active'])
            assert second_result[0] == 0 and second_result[1]['reason'] == 'max_active_prs' and active == 1, (second_result, active)

            # Conflicting IDs for the same source must not overwrite the occupied slot.
            set_limit(2)
            state['count_visibility'] = [pr_row(source, 9999)]
            conflict = publish(False)
            assert conflict[0] == 5 and 'conflicting Azure source PR identity' in conflict[1], conflict
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is None
            state.clear(); state.update(reset()); set_limit(1)
            assert publish()[1]['result'] == 'created'
            state['count_visibility'] = []

            # A missing direct PR lookup freezes rather than treating the slot as free.
            saved_pr = state['prs'].pop()
            unavailable = publish(False)
            assert unavailable[0] == 5 and 'HTTP 404' in unavailable[1], unavailable
            state['prs'].append(saved_pr)
            assert publish(False)[1]['reason'] == 'max_active_prs'  # slot was preserved

            # Recreate the case and retire only after the direct PR detail is terminal.
            state.clear(); state.update(reset())
            assert publish()[1]['result'] == 'created'
            state['prs'][0]['status'] = 'abandoned'
            state['count_visibility'] = []
            assert publish(False)[1]['reason'] == 'max_active_prs'
            state['prs'][0]['status'] = 'completed'
            retired = publish(False)
            assert retired[0] == 0 and retired[1]['result'] == 'created', retired

            # Use ordinary complete lists to verify filter and pagination failure.
            state.clear()
            state.update(reset())
            state['prs'] = [
                pr_row('refs/heads/upkeep/' + '9' * 32, 2, createdBy={'id': 'other'}),
                pr_row('refs/heads/other-automation', 3),
                pr_row('refs/heads/upkeep/' + '8' * 32, 4, targetRefName='refs/heads/other'),
                pr_row('refs/heads/upkeep/' + '7' * 32, 5, status='completed'),
            ]
            filtered = publish()
            assert filtered[0] == 0 and filtered[1]['result'] == 'created', filtered
            state.clear()
            state.update(reset())
            state['count_header'] = 'more'
            paginated = publish()
            assert paginated[0] == 5 and 'paginated' in paginated[1], paginated
            assert all(kind == 'coord' for kind, _ in state['posts']), state['posts']
            state.clear()
            state.update(reset())
            state['prs'] = [pr_row('refs/heads/unrelated-' + str(i), i + 1,
                                  createdBy={'id': 'other'}) for i in range(101)]
            broad_page = publish()
            assert broad_page[0] == 0 and broad_page[1]['result'] == 'created', broad_page

            # Ambiguous create does retain the held ref until explicit recovery.
            state.clear()
            state.update(reset())
            state['delay_create'] = True
            uncertain = publish()
            assert uncertain[0] == 5 and 'HTTP 503' in uncertain[1], uncertain
            assert sum(kind == 'pr' for kind, _ in state['posts']) == 1
            state['delay_create'] = False
            assert state['pending'] is not None and len(state['prs']) == 0
            waiting = publish(False)
            assert waiting[0] == 5 and 'coordination ref held' in waiting[1], waiting
            assert json.loads(state['commits'][state['refs'][coord]]['coord_file'])['held'] is not None

            state.clear()
            state.update(reset())
            del state['refs'][coord]
            set_limit(None)
            uncoordinated = publish()
            assert uncoordinated[0] == 0 and uncoordinated[1]['result'] == 'created', uncoordinated
            assert state['count_lists'] == 0 and not any(kind == 'coord' for kind, _ in state['posts'])
            # The ref advanced even though the source push returned a gateway
            # error. Verify that head and reconcile without repeating the push.
            state.clear()
            state.update(reset())
            state['push_status'] = 503
            recovered = publish()
            assert recovered[0] == 0 and recovered[1]['result'] == 'created', recovered
            assert recovered[1]['source_head'] == state['refs'][source]
            repeated = publish()
            assert repeated[0] == 0 and repeated[1]['result'] == 'unchanged', repeated
            assert state['attempts'] == ['refs', 'pushes', 'pullrequests'], state['attempts']
            print('stale snapshots, direct slot retirement, ambiguous create, and filtered counts passed')

            violations = []
            if zero[0] == 0 and zero[1].get('result') == 'created':
                violations.append('zero cap created a PR from a stale own-source row')
            if active > 1:
                violations.append('cap 1 admitted two active PRs across retained-ref handoff')
            assert not violations, '; '.join(violations)
        finally:
            server.shutdown()
            thread.join()
