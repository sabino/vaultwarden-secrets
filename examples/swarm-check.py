#!/usr/bin/env python3
"""One-shot Swarm validation for a manager with a local vws image and bw."""
import argparse
import getpass
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import time

IMAGE = 'vws-local:0.3.0'
BASE = Path('/opt/vws')
TARGETS = ('config.toml', 'client_secret', 'master_password')


def docker(*args, payload=None):
    result = subprocess.run(['docker', *args], input=payload, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL, timeout=40)
    if result.returncode:
        raise RuntimeError('Docker operation failed: ' + ' '.join(args[:2]))
    return result.stdout.decode().strip()


def check(names, probe):
    service = 'vws-check-' + secrets.token_hex(6)
    node = docker('info', '--format', '{{.Swarm.NodeID}}')
    args = ['service', 'create', '--detach', '--no-resolve-image', '--name', service,
            '--constraint', 'node.id==' + node, '--restart-condition', 'none',
            '--user', '10001:10001', '--read-only', '--limit-memory', '512M',
            '--limit-cpu', '1', '--cap-drop', 'ALL', '--log-driver', 'none',
            '--mount', 'type=bind,source=/opt/vws/bw,target=/opt/bw/bw,readonly']
    for name, target in zip(names, TARGETS):
        args += ['--secret', f'source={name},target={target},uid=10001,gid=10001,mode=0400']
    if probe:
        args += ['--entrypoint', '/bin/sh', IMAGE, '-ec',
                 'for f in config.toml client_secret master_password; do test -s /run/secrets/$f; done; '
                 'export BITWARDENCLI_APPDATA_DIR=$(mktemp -d /dev/shm/probe.XXXXXX); '
                 '/opt/bw/bw --version && /usr/local/bin/vws --version']
    else:
        args += [IMAGE, 'check']
    sid = docker(*args)
    try:
        deadline = time.monotonic() + 200
        while time.monotonic() < deadline:
            tasks = docker('service', 'ps', '--no-trunc', '-q', sid).splitlines()
            if tasks:
                state = docker('inspect', '--format', '{{.Status.State}}', tasks[0])
                if state == 'complete':
                    print('Probe passed.' if probe else 'Swarm account check passed.', flush=True)
                    return
                if state in ('failed', 'rejected', 'shutdown', 'orphaned', 'remove'):
                    raise RuntimeError(f'Swarm task {state}; check credentials, scope and worker prerequisites')
            time.sleep(2)
        raise RuntimeError('Swarm task timed out')
    finally:
        docker('service', 'rm', sid)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('action', choices=['probe', 'enroll', 'check'])
    parser.add_argument('--stdin-json', action='store_true',
                        help='Only for a private pipe over an authenticated connection')
    opts = parser.parse_args()
    probe = opts.action == 'probe'
    prefix = 'vws_test_' + secrets.token_hex(5) if probe else 'vws'
    names = [f'{prefix}_{part}_v1' for part in ('config', 'api', 'password')]
    if opts.action == 'check':
        return check(names, False)
    if set(names) & set(docker('secret', 'ls', '--format', '{{.Name}}').splitlines()):
        raise RuntimeError('Secret name already in use. No changes made.')
    if probe:
        inputs = [secrets.token_bytes(32) for _ in names]
    else:
        config = (BASE / 'admin/config.toml').read_bytes()
        if opts.stdin_json:
            if sys.stdin.isatty():
                raise RuntimeError('Refusing unmasked terminal input')
            record = json.loads(sys.stdin.buffer.read(65536))
            api, password = record['client_secret'], record['master_password']
        else:
            if not sys.stdin.isatty():
                raise RuntimeError('Use an interactive terminal')
            api = getpass.getpass('API client_secret: ')
            password = getpass.getpass('Service account master password: ')
        for value in (api, password):
            if not value or any(c in value for c in '\0\r\n'):
                raise RuntimeError('Invalid credential input')
        inputs = [config, api.encode(), password.encode()]
    created = []
    try:
        for name, value in zip(names, inputs):
            created.append(docker('secret', 'create', name, '-', payload=value))
        check(names, probe)
        if not probe:
            created.clear()
    finally:
        for sid in created:
            for _ in range(12):
                try:
                    docker('secret', 'rm', sid)
                    break
                except RuntimeError:
                    time.sleep(1)
            else:
                print('Cleanup needed for secret ID ' + sid, file=sys.stderr)


if __name__ == '__main__':
    os.umask(0o077)
    try:
        main()
    except RuntimeError as err:
        sys.exit(str(err))
    except (ValueError, KeyError, TypeError, OSError, subprocess.TimeoutExpired):
        sys.exit('Setup failed. Check configuration, input and Docker availability.')
