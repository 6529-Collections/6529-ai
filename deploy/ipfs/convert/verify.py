#!/usr/bin/env python3
"""Checks the conversion records against the IPFS node: each output's CID is
pinned and sits in its model's MFS folder with the recorded size, and each
model's last recorded folder CID is pinned and is still the folder's CID.
Prints one line a problem and a count at the end; exits 1 on any problem.

usage: verify.py RECORDS_DIR
Run as root with IPFS_PATH and, unless it is "ipfs", IPFS_USER set.
"""
import os
import subprocess
import sys

IPFS = ['sudo', '-u', os.environ.get('IPFS_USER', 'ipfs'), 'env', 'IPFS_PATH=' + os.environ['IPFS_PATH'], 'ipfs']
MFS = '/6529-ai/models'


def ipfs(*args):
    r = subprocess.run(IPFS + list(args), capture_output=True, text=True)
    return r.stdout.strip() if r.returncode == 0 else None


def pinned(cid):
    out = ipfs('pin', 'ls', '--type=recursive', cid)
    return bool(out) and out.split()[0] == cid


def main():
    rec = sys.argv[1]
    bad = 0
    rows = [l.rstrip('\n').split('\t') for l in open(f'{rec}/tier-b-gguf.tsv') if l.strip()]
    for model, name, cid, sha, size, *_ in rows:
        path = f'{MFS}/{model}/{name}'
        if not pinned(cid):
            print('not pinned', model, name, cid)
            bad += 1
        if ipfs('files', 'stat', '--hash', path) != cid:
            print('MFS CID differs', path)
            bad += 1
        if ipfs('files', 'stat', '--format=<size>', path) != size:
            print('MFS size differs', path)
            bad += 1
    folders = {}
    for l in open(f'{rec}/tier-b-gguf-dirs.tsv'):
        if l.strip():
            model, cid = l.split()
            folders[model] = cid
    for model, cid in folders.items():
        if not pinned(cid):
            print('folder not pinned', model, cid)
            bad += 1
        if ipfs('files', 'stat', '--hash', f'{MFS}/{model}') != cid:
            print('folder CID changed since', model, cid)
            bad += 1
    print(f'{len(rows)} outputs, {len(folders)} folders checked, {bad} problems')
    sys.exit(1 if bad else 0)


if __name__ == '__main__':
    main()
