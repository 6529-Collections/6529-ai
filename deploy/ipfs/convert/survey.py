#!/usr/bin/env python3
"""Reads each listed model's pinned config.json and safetensors headers from
the IPFS node's MFS, and its pin results. Writes one JSON line a model with
its architectures, model types, weight dtypes and parameter count, and the
files whose pin result is not "ok".

usage: survey.py FILES.tsv OUT.jsonl

FILES.tsv has one file a line: model, file name, sha256, bytes, git SHA-1.
Run as root with PIN_DIR (the folder of pin-from-urls.sh's out*.tsv files),
IPFS_PATH and, unless it is "ipfs", IPFS_USER set; it calls ipfs as that
user.
"""
import collections
import glob
import json
import os
import struct
import subprocess
import sys

IPFS = ['sudo', '-u', os.environ.get('IPFS_USER', 'ipfs'), 'env', 'IPFS_PATH=' + os.environ['IPFS_PATH'], 'ipfs']
PIN = os.environ['PIN_DIR']
MFS = '/6529-ai/models'


def ipfs(*args, binary=False):
    r = subprocess.run(IPFS + list(args), capture_output=True)
    if r.returncode:
        return None
    return r.stdout if binary else r.stdout.decode('utf-8', 'replace')


def st_header(path):
    head = ipfs('files', 'read', '--count', '8', path, binary=True)
    if not head or len(head) < 8:
        return None
    n = struct.unpack('<Q', head)[0]
    if n > 100_000_000:
        return None
    raw = ipfs('files', 'read', '--offset', '8', '--count', str(n), path, binary=True)
    try:
        return json.loads(raw)
    except Exception:
        return None


def main():
    files = collections.defaultdict(list)
    for line in open(sys.argv[1], encoding='utf-8'):
        p = line.rstrip('\n').split('\t')
        if p and p[0]:
            files[p[0]].append(p[1])
    status = collections.defaultdict(set)
    for fn in glob.glob(PIN + '/out*.tsv') + glob.glob(PIN + '/s*/out*.tsv'):
        for line in open(fn, encoding='utf-8', errors='replace'):
            p = line.rstrip('\n').split('\t')
            if len(p) >= 4:
                status[(p[0], p[1])].add(p[3])
    with open(sys.argv[2], 'w', encoding='utf-8') as out:
        for m, names in files.items():
            rec = {'model': m, 'n_files': len(names)}
            rec['not_ok'] = [n for n in names if 'ok' not in status.get((m, n), set())]
            cfg_raw = ipfs('files', 'read', f'{MFS}/{m}/config.json')
            if cfg_raw:
                try:
                    c = json.loads(cfg_raw)
                    rec['arch'] = c.get('architectures')
                    rec['model_type'] = c.get('model_type')
                    rec['dtype'] = c.get('torch_dtype') or c.get('dtype')
                    for sub in ('text_config', 'vision_config', 'audio_config', 'llm_config', 'thinker_config', 'talker_config'):
                        if isinstance(c.get(sub), dict):
                            rec[sub] = {k: c[sub].get(k) for k in ('architectures', 'model_type') if c[sub].get(k)}
                    if c.get('auto_map'):
                        rec['auto_map'] = sorted(c['auto_map'])
                except Exception as e:
                    rec['config_error'] = str(e)[:80]
            else:
                rec['config'] = None
            dt = collections.Counter()
            params = 0
            for n in names:
                if n.endswith('.safetensors'):
                    h = st_header(f'{MFS}/{m}/{n}')
                    if h is None:
                        rec.setdefault('unreadable', []).append(n)
                        continue
                    for k, v in h.items():
                        if k == '__metadata__':
                            continue
                        e = 1
                        for d in v['shape']:
                            e *= d
                        params += e
                        dt[v['dtype']] += e
            rec['params'] = params
            rec['st_dtypes'] = dict(dt)
            out.write(json.dumps(rec) + '\n')
            out.flush()


if __name__ == '__main__':
    main()
