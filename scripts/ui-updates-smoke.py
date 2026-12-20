#!/usr/bin/env python3
"""Exercise browser update transactions using disposable test-signed artifacts."""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import ssl
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.parse


def version(path):
    with tarfile.open(path, 'r:gz') as archive:
        return json.load(archive.extractfile('manifest.json'))['version']


def main():
    if len(sys.argv) != 4:
        raise SystemExit('usage: ui-updates-smoke.py KIT_A.tar.gz BUNDLE_B.tar.gz BUNDLE_BAD.tar.gz')
    kit, bundle, bad = map(lambda p: Path(p).resolve(strict=True), sys.argv[1:])
    with tempfile.TemporaryDirectory(prefix='fu-') as tmp:
        root = Path(tmp)
        env = dict(os.environ, HOME=str(root / 'home'), FORMALYS_HOME=str(root / 'state'))
        (root / 'home').mkdir()
        with socket.socket() as sock:
            sock.bind(('127.0.0.1', 0))
            port = sock.getsockname()[1]
        origin = f'https://formalys.test:{port}'
        env.update(FORMALYS_ORIGIN=origin, FORMALYS_LISTEN=f'127.0.0.1:{port}')
        extract = root / 'kit'
        extract.mkdir()
        # Fixture is a trusted CI-generated kit; extract with tar's traversal protections.
        subprocess.run(['tar', '-xzf', str(kit), '-C', str(extract)], check=True)
        launchers = list(extract.rglob('formalys-home'))
        assert len(launchers) == 1
        pkg = launchers[0].parent
        assert json.loads((pkg / 'build-info.json').read_text())['test-build'] is True
        state = root / 'state'
        def cli(*args, extra=None, check=True):
            return subprocess.run([str(launchers[0]), *args], cwd=pkg, env=dict(env, **(extra or {})),
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=check, text=True)
        cookie = None
        key = None
        def request(method, path, body=None, headers=None):
            nonlocal cookie
            context = ssl.create_default_context(cafile=str(state / 'tls/ca.crt'))
            class Connection(http.client.HTTPSConnection):
                def connect(self):
                    raw = socket.create_connection(('127.0.0.1', port), self.timeout)
                    self.sock = self._context.wrap_socket(raw, server_hostname='formalys.test')
            conn = Connection('formalys.test', port, context=context, timeout=10)
            h = {'Host': f'formalys.test:{port}', 'X-Formalys-Scope': 'alice/inventory'}
            if cookie: h['Cookie'] = cookie
            h.update(headers or {})
            try:
                conn.request(method, path, body=body, headers={k:v for k,v in h.items() if v is not None})
                res = conn.getresponse()
                data = res.read()
                if res.getheader('Set-Cookie'): cookie = res.getheader('Set-Cookie').split(';', 1)[0]
                return res.status, json.loads(data) if data else None
            finally:
                conn.close()
        def login():
            status, _ = request('POST', '/api/login', json.dumps({'key': key}),
                                {'Origin': origin, 'Content-Type': 'application/json'})
            assert status == 200, status
        def ident(): return f'{int(time.time())}-{secrets.token_hex(16)}'
        def post(op, body, rid=None, raw=False, extra=None):
            rid = rid or ident()
            headers = {'Origin': origin, 'X-Formalys-Update-Id': rid,
                       'Content-Type': 'application/octet-stream' if raw else 'application/json'}
            headers.update(extra or {})
            status, result = request('POST', '/api/updates/' + op,
                                     body if raw else json.dumps(body).encode(), headers)
            return rid, status, result
        def wait(rid, wanted):
            deadline = time.monotonic() + 180
            last = None
            while time.monotonic() < deadline:
                try:
                    status, data = request('GET', '/api/updates?id=' + urllib.parse.quote(rid))
                    last = (status, data)
                    if status == 401:
                        login()
                    elif status == 200 and data.get('job') and data['job']['state'] in ('succeeded', 'failed', 'restored'):
                        assert data['job']['state'] == wanted, data
                        return data['job']
                except (OSError, http.client.HTTPException, ssl.SSLError):
                    pass
                time.sleep(1)
            raise AssertionError(f'receipt timeout: {rid}; last reply {last}')
        def job(op, payload, wanted='succeeded', raw=False):
            rid, status, data = post(op, payload, raw=raw)
            assert status == 202, (op, status, data)
            return rid, wait(rid, wanted)
        try:
            cli('init')
            a = json.loads((state / 'current.json').read_text())['current']
            b, c = version(bundle), version(bad)
            cli('start')
            key = cli('key').stdout.strip()
            login()
            assert request('GET', '/api/updates')[0] == 403
            cli('update-operator', 'grant', 'alice', 'inventory')
            assert request('GET', '/api/updates')[0] == 200
            assert request('GET', '/api/updates', headers={'X-Formalys-Scope': None})[0] != 200
            assert post('check', {}, extra={'Origin': 'https://wrong.invalid'})[1] == 403
            print('PASS grant, scope and origin')
            status, form = request('GET', '/api/form'); assert status == 200
            status, _ = request('POST', '/api/records', json.dumps({'op':'create','revision':form['revision'],'values':['ui-update-record']}), {'Origin':origin,'Content-Type':'application/json'})
            assert status == 200
            rid, _ = job('upload', bundle.read_bytes(), raw=True)
            same = post('upload', bundle.read_bytes(), rid=rid, raw=True)
            assert same[1] == 202 and same[2]['id'] == rid, same
            conflict = post('upload', bad.read_bytes(), rid=rid, raw=True)
            assert conflict[1] == 409 and conflict[2]['error'] == 'id_conflict', conflict
            print('PASS upload and durable idempotency')
            _, receipt = job('apply', {'version':b,'if_current':a,'confirm':True})
            assert receipt['active_version'] == b
            login()
            status, records = request('GET', '/api/records?page=1&q=ui-update-record')
            assert status == 200 and records['total'] == 1
            _, receipt = job('rollback', {'version':a,'if_current':b,'confirm':True})
            assert receipt['active_version'] == a
            _, receipt = job('apply', {'version':b,'if_current':a,'confirm':True})
            assert receipt['active_version'] == b
            job('upload', bad.read_bytes(), raw=True)
            _, receipt = job('apply', {'version':c,'if_current':b,'confirm':True}, 'restored')
            assert receipt['active_version'] == b
            print('PASS apply, rollback, data and failed trial recovery')
            cli('update-operator', 'revoke', 'alice', 'inventory')
            assert request('GET', '/api/updates')[0] == 403
            db = sqlite3.connect(f'file:{state}/updater/state.sqlite3?mode=ro', uri=True)
            try:
                rows = db.execute('SELECT * FROM audit').fetchall()
                assert rows and key not in repr(rows)
            finally: db.close()
            print('PASS revoke and secret-free audit')
            # TODO(contract): specify whether FORMALYS_TEST_CRASH is inherited by the detached supervisor on start.
            cli('update-operator', 'grant', 'alice', 'inventory')
            cli('stop')
            cli('start', extra={'FORMALYS_TEST_CRASH':'trial'})
            rid, status, _ = post('rollback', {'version':a,'if_current':b,'confirm':True})
            assert status == 202
            time.sleep(5)
            cli('start', check=False)
            receipt = wait(rid, 'restored')
            assert receipt['active_version'] == b
            print('PASS crash during trial recovers')
        finally:
            cli('stop', check=False)

if __name__ == '__main__':
    main()
