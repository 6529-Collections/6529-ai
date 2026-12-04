#!/usr/bin/env python3
"""Converts pinned safetensors models to GGUF with llama.cpp's
convert_hf_to_gguf.py, or to whisper.cpp's ggml format, adds each output to
the IPFS node with the same CID profile as pin-from-urls.sh, copies it into
the model's MFS folder as gguf__<file>, and pins the folder again.

usage: convert.py PLAN.jsonl FILES.tsv

PLAN.jsonl has one conversion a line:
  {"model": MFS folder, "engine": "llama" or "whisper", "base": output name,
   "prefix": "" or the "<subfolder>__" of one component of a bundle,
   "outtype": "f16" or "bf16", "mmproj": bool, "q4": bool,
   "memory_max": optional systemd MemoryMax for this model's converter,
   "flags": optional extra converter flags for the language model runs}
Lines of the same model must be next to each other; the folder is pinned
after its last line.
FILES.tsv has one pinned file a line: model, file name, sha256, bytes, git
blob SHA-1 (for small files without a published SHA-256).

Each source file is read out of MFS into $W/work and checked against its
pinned SHA-256 or git blob SHA-1 before any conversion runs. Files ending in
.py are never copied, and the converters run with Hugging Face's offline
switches on, so no code from a model repository can run or be fetched.
Every converter runs at the lowest CPU and I/O priority, in a systemd scope
capped at MEMORY_MAX and at 1 GB under the memory available when it starts,
with the highest OOM score. Before each model the free
disk must stay above RESERVE bytes after the model's estimated needs, or the
run waits, and stops after WAIT_MAX seconds. Outputs are added and pinned
by CID at once, but copied into a model's MFS folder only after the pin
stream that pinned its sources has also pinned that folder (a "dir" line in
an out*.tsv under PIN_DIR), so the stream's folder CID stays the one of the
sources alone. The run waits up to FOLDER_WAIT_MAX seconds for that.
Results are appended to $W/records/*.tsv. A model with
$W/state/<model>.done (all done) or .added (outputs added, MFS copies
pending) is not converted again, so a second run picks up where one stopped.

Run as root, with these set:
  PIN_DIR    the folder of pin-from-urls.sh's out*.tsv files (and */out*.tsv)
  IPFS_PATH  the node's repository
  IPFS_USER  the node's user (default ipfs)
  W          the work folder (default: the parent of this script's folder)
  READERS    how many 64 MiB ranges of one file to read at once (default 6)
  MEM_FREE   bytes of available memory a converter waits for (default 7e9),
             at most MEM_WAIT_MAX seconds (default 6 hours)
The work folder holds src/ (fetch-sources.sh), venv/ (setup-venv.sh) and
whisper-assets/ (make-mel-filters.py).
"""
import glob
import hashlib
import json
import os
import shlex
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

W = os.environ.get('W') or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PIN = os.environ['PIN_DIR']
MFS = '/6529-ai/models'
RESERVE = int(float(os.environ.get('RESERVE', 220e9)))
WAIT_MAX = int(os.environ.get('WAIT_MAX', 3 * 3600))
FOLDER_WAIT_MAX = int(os.environ.get('FOLDER_WAIT_MAX', 72 * 3600))
MEMORY_MAX = os.environ.get('MEMORY_MAX', '7G')
READERS = int(os.environ.get('READERS', 6))
MEM_FREE = int(float(os.environ.get('MEM_FREE', 7e9)))
MEM_WAIT_MAX = int(os.environ.get('MEM_WAIT_MAX', 6 * 3600))
PIECE = 64 << 20
IPFS = ['sudo', '-u', os.environ.get('IPFS_USER', 'ipfs'), 'env', 'IPFS_PATH=' + os.environ['IPFS_PATH'], 'ipfs']
# The flags pin-from-urls.sh uses: CIDv1, raw leaves, SHA-256, 1 MiB chunks.
ADD = ['add', '-Q', '--pin=true', '--cid-version=1', '--raw-leaves', '--chunker=size-1048576']
LLAMA = f'{W}/src/llama.cpp'
WHISPER = f'{W}/src/whisper.cpp'
PY = f'{W}/venv/bin/python'


def to_bytes(size):
    units = {'K': 1 << 10, 'M': 1 << 20, 'G': 1 << 30}
    return int(float(size[:-1]) * units[size[-1]]) if size[-1] in units else int(size)


def mem_available():
    for line in open('/proc/meminfo'):
        if line.startswith('MemAvailable:'):
            return int(line.split()[1]) * 1024
    return 0


def limit(memory_max=None):
    # The cap is also kept 1 GB under the memory available now, so that a
    # converter that needs more is stopped inside its own scope before the
    # kernel runs short of memory as a whole.
    cap = min(to_bytes(memory_max or MEMORY_MAX), mem_available() - (1 << 30))
    return ['systemd-run', '--scope', '--quiet', '-p', f'MemoryMax={max(cap, 1 << 30)}',
            '-p', 'MemorySwapMax=0', 'nice', '-n', '19', 'ionice', '-c3']


TOOL = {'llama': 'llama.cpp b12110 cd959bae', 'whisper': 'whisper.cpp v1.9.5 d1be6fde'}
ENV = dict(os.environ, HF_HUB_OFFLINE='1', TRANSFORMERS_OFFLINE='1', HF_DATASETS_OFFLINE='1',
           HF_HOME=f'{W}/hf-home', PYTHONNOUSERSITE='1', PYTHONDONTWRITEBYTECODE='1')
SKIP_COPY = ('.py',)


def log(msg):
    print(time.strftime('%H:%M:%S', time.gmtime()), msg, flush=True)


def rec(name, *cols):
    os.makedirs(f'{W}/records', exist_ok=True)
    with open(f'{W}/records/{name}', 'a', encoding='utf-8') as f:
        f.write('\t'.join(str(c) for c in cols) + '\n')


def ipfs(*args, stdin=None):
    r = subprocess.run(IPFS + list(args), stdin=stdin, capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(f'ipfs {" ".join(args[:2])}: {r.stderr.strip()[:300]}')
    return r.stdout.strip()


def pin_results():
    ok, dirs = set(), set()
    for fn in glob.glob(PIN + '/out*.tsv') + glob.glob(PIN + '/s*/out*.tsv'):
        for line in open(fn, encoding='utf-8', errors='replace'):
            p = line.rstrip('\n').split('\t')
            if len(p) >= 4 and p[3] == 'ok':
                (dirs.add(p[0]) if p[1] == 'dir' else ok.add((p[0], p[1])))
    return ok, dirs


def free_bytes():
    return shutil.disk_usage(W).free


def short(path):
    return path.replace(W, '$W')


def read_mfs(mfs_path, path, size):
    """Copies one MFS file to path. A file larger than PIECE is read in
    PIECE-sized ranges, READERS at a time: each read waits on the node's
    block store, so parallel ranges are faster than one stream."""
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o644)
    try:
        os.ftruncate(fd, size)

        def piece(off):
            count = min(PIECE, size - off)
            r = subprocess.run(IPFS + ['files', 'read', '--offset', str(off), '--count', str(count), mfs_path],
                               capture_output=True)
            if r.returncode or len(r.stdout) != count:
                raise RuntimeError(f'ipfs files read {mfs_path} at {off}: {r.stderr.decode()[:200]}')
            os.pwrite(fd, r.stdout, off)

        with ThreadPoolExecutor(READERS if size > PIECE else 1) as pool:
            list(pool.map(piece, range(0, max(size, 1), PIECE)))
    finally:
        os.close(fd)


def copy_sources(model, prefix, files, dest):
    """Reads the model's files under prefix out of MFS into dest, checking
    each against the pin list. Returns [(file name, sha256)]."""
    out = []
    for name, sha, size, sha1 in files:
        if not name.startswith(prefix) or name.lower().endswith(SKIP_COPY):
            continue
        rel = name[len(prefix):].replace('__', '/')
        path = os.path.join(dest, rel)
        os.makedirs(os.path.dirname(path), exist_ok=True)
        read_mfs(f'{MFS}/{model}/{name}', path, int(size))
        h256 = hashlib.sha256()
        h1 = hashlib.sha1(b'blob %d\0' % int(size))
        n = 0
        with open(path, 'rb') as f:
            while True:
                b = f.read(8 << 20)
                if not b:
                    break
                h256.update(b)
                h1.update(b)
                n += len(b)
        got = h256.hexdigest()
        if n != int(size) or (sha and got != sha) or (not sha and h1.hexdigest() != sha1):
            raise RuntimeError(f'MISMATCH {model}/{name}: {n} bytes, sha256 {got}, sha1 {h1.hexdigest()}')
        out.append((name, got))
    return out


def run(cmd, logf, memory_max=None):
    # The IPFS daemon's memory grows and shrinks with the pin streams; start a
    # converter only when MEM_FREE bytes are available, or after MEM_WAIT_MAX
    # seconds.
    waited = 0
    while mem_available() < MEM_FREE and waited < MEM_WAIT_MAX:
        if waited % 3600 == 0:
            log(f'  waiting for memory: {mem_available()} bytes available')
        time.sleep(60)
        waited += 60
    with open(logf, 'a') as lf:
        lf.write('$ ' + shlex.join(cmd) + '\n')
        lf.flush()
        r = subprocess.run(limit(memory_max) + cmd, cwd=f'{W}/tmp', env=ENV, stdout=lf, stderr=subprocess.STDOUT)
    if r.returncode:
        tail = open(logf, errors='replace').read().strip().splitlines()[-3:]
        raise RuntimeError(f'exit {r.returncode}: ' + ' | '.join(t[:200] for t in tail))


def check_gguf(path):
    code = ('import sys; sys.path.insert(0, sys.argv[1]); from gguf import GGUFReader; '
            'r = GGUFReader(sys.argv[2]); f = r.fields["general.architecture"]; '
            'print(len(r.tensors), bytes(f.parts[f.data[0]]).decode())')
    r = subprocess.run(limit() + [PY, '-I', '-c', code, f'{LLAMA}/gguf-py', path], cwd=f'{W}/tmp', env=ENV,
                       capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(f'GGUF check failed for {path}: {r.stderr.strip()[-200:]}')
    return r.stdout.strip()


def convert(e, src, out, logf):
    """Returns [(path, quantization, command)]."""
    base, res = e['base'], []
    if e['engine'] == 'whisper':
        cmd = [PY, f'{WHISPER}/models/convert-h5-to-ggml.py', src, f'{W}/whisper-assets', out]
        run(cmd, logf, e.get('memory_max'))
        path = f'{out}/ggml-{base}.bin'
        os.rename(f'{out}/ggml-model.bin', path)
        return [(path, 'F16', cmd)]
    conv = [PY, f'{LLAMA}/convert_hf_to_gguf.py', src]
    text_flags = e.get('flags', [])
    jobs = [(e['outtype'].upper(), ['--outtype', e['outtype']] + text_flags,
             f'{out}/{base}-{e["outtype"].upper()}.gguf'),
            ('Q8_0', ['--outtype', 'q8_0'] + text_flags, f'{out}/{base}-Q8_0.gguf')]
    if e.get('mmproj'):
        jobs.append(('F16 (mmproj)', ['--mmproj', '--outtype', 'f16'], f'{out}/mmproj-{base}-F16.gguf'))
    for quant, flags, path in jobs:
        cmd = conv + flags + ['--outfile', path]
        run(cmd, logf, e.get('memory_max'))
        info = check_gguf(path)
        log(f'  {os.path.basename(path)}: {info}')
        res.append((path, quant, cmd))
    return res


def add_output(path):
    """Adds one output to the node, pinned. Returns its CID, SHA-256 and size."""
    h = hashlib.sha256()
    n = 0
    with open(path, 'rb') as f:
        while True:
            b = f.read(8 << 20)
            if not b:
                break
            h.update(b)
            n += len(b)
    with open(path, 'rb') as f:
        cid = ipfs(*ADD, stdin=f)
    if not cid:
        raise RuntimeError(f'no CID for {path}')
    return cid, h.hexdigest(), n


def finish(model, added):
    """Copies the added outputs into the model's MFS folder and pins the
    folder. added is [(MFS file name, CID)]."""
    t0 = time.time()
    for name, cid in added:
        dest = f'{MFS}/{model}/{name}'
        subprocess.run(IPFS + ['files', 'rm', dest], capture_output=True)
        ipfs('files', 'cp', f'/ipfs/{cid}', dest)
    folder = ipfs('files', 'stat', '--hash', f'{MFS}/{model}')
    ipfs('pin', 'add', folder)
    rec('tier-b-gguf-dirs.tsv', model, folder)
    open(f'{W}/state/{model}.done', 'w').write(folder + '\n')
    log(f'  folder {model} {folder} pinned, {time.time() - t0:.0f} s')


def main():
    try:
        open('/proc/self/oom_score_adj', 'w').write('1000')
    except OSError:
        pass
    plan = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
    files = {}
    for line in open(sys.argv[2], encoding='utf-8'):
        p = line.rstrip('\n').split('\t')
        if len(p) >= 4 and p[0]:
            files.setdefault(p[0], []).append((p[1], p[2], p[3], p[4] if len(p) > 4 else ''))
    for d in ('work', 'out', 'tmp', 'state', 'logs', 'records', 'hf-home'):
        os.makedirs(f'{W}/{d}', exist_ok=True)
    models = []
    for e in plan:
        if not models or models[-1][0] != e['model']:
            models.append((e['model'], []))
        models[-1][1].append(e)
    t_start = time.time()
    for model, entries in models:
        if os.path.exists(f'{W}/state/{model}.done') or os.path.exists(f'{W}/state/{model}.added'):
            continue
        ok, _ = pin_results()
        if not do_model(model, entries, files, ok):
            break
    # A pin stream pins a model's folder only after all its files. The MFS
    # copies wait for that, so the stream's own folder CID stays the one of
    # the sources alone.
    idle = 0
    while True:
        waiting = [os.path.basename(p)[:-6] for p in glob.glob(f'{W}/state/*.added')
                   if not os.path.exists(p[:-6] + '.done')]
        if not waiting:
            break
        _, dirs = pin_results()
        ready = [m for m in waiting if m in dirs]
        for m in ready:
            try:
                finish(m, json.load(open(f'{W}/state/{m}.added')))
            except Exception as ex:
                log(f'FAILED {m}: {ex}')
                rec('tier-b-gguf-failed.tsv', m, str(ex)[:500])
                os.rename(f'{W}/state/{m}.added', f'{W}/state/{m}.added-failed')
        if ready:
            idle = 0
            continue
        if idle >= FOLDER_WAIT_MAX:
            log('STOP: the pin streams have not pinned the folders of ' + ' '.join(waiting))
            break
        if idle % 3600 == 0:
            log(f'WAIT: {len(waiting)} folders wait for their pin stream: ' + ' '.join(waiting))
        time.sleep(600)
        idle += 600
    log(f'done in {time.time() - t_start:.0f} s')


def do_model(model, entries, files, ok):
    """Converts one model and adds its outputs, pinned by CID. The outputs go
    into the model's MFS folder at once if its pin stream has pinned the
    folder; otherwise the run notes them in state/<model>.added for later.
    Returns False when the run must stop."""
    missing = [n for n, *_ in files.get(model, []) if (model, n) not in ok]
    if missing:
        log(f'SKIP {model}: files not ok: {missing[:5]}')
        rec('tier-b-gguf-failed.tsv', model, 'source files not ok: ' + ' '.join(missing))
        return True
    need = 0
    for e in entries:
        src = sum(int(s) for n, _, s, _ in files[model] if n.startswith(e['prefix']))
        need += 3 * src + 1_000_000_000
    waited = 0
    while free_bytes() - need < RESERVE:
        if waited >= WAIT_MAX:
            log(f'STOP: {free_bytes()} bytes free, {model} needs {need} and {RESERVE} must stay free')
            rec('tier-b-gguf-failed.tsv', model, f'stopped: not enough free disk ({free_bytes()} bytes)')
            return False
        log(f'WAIT {model}: {free_bytes()} bytes free, needs {need} plus the reserve')
        time.sleep(300)
        waited += 300
    t0 = time.time()
    log(f'== {model}: {free_bytes()} bytes free, needs up to {need}')
    logf = f'{W}/logs/{model}.log'
    rows = []
    try:
        for e in entries:
            key = model + ('/' + e['prefix'].rstrip('_') if e['prefix'] else '')
            src = f'{W}/work/{model}/{e["base"]}'
            out = f'{W}/out/{model}/{e["base"]}'
            shutil.rmtree(src, ignore_errors=True)
            shutil.rmtree(out, ignore_errors=True)
            os.makedirs(src)
            os.makedirs(out)
            sources = copy_sources(model, e['prefix'], files[model], src)
            log(f'  {key}: {len(sources)} source files checked')
            for path, quant, cmd in convert(e, src, out, logf):
                rows.append((path, quant, cmd, sources, e['engine']))
            if e.get('q4'):
                log(f'  {key}: no Q4_K_M, llama-quantize is not built')
        added = []
        for path, quant, cmd, sources, engine in rows:
            cid, sha, n = add_output(path)
            name = 'gguf__' + os.path.basename(path)
            srcs = ';'.join(f'{f}:{sha256}' for f, sha256 in sources)
            rec('tier-b-gguf.tsv', model, name, cid, sha, n, quant, srcs, TOOL[engine],
                shlex.join(short(c) for c in cmd))
            added.append((name, cid))
            log(f'  added {os.path.basename(path)} {n} {cid}')
        json.dump(added, open(f'{W}/state/{model}.added', 'w'))
        log(f'  {model}: converted and added in {time.time() - t0:.0f} s')
        if model in pin_results()[1]:
            finish(model, added)
        else:
            log(f'  {model}: the MFS copies wait until its pin stream has pinned the folder')
    except Exception as ex:
        log(f'FAILED {model}: {ex}')
        rec('tier-b-gguf-failed.tsv', model, str(ex)[:500])
    finally:
        shutil.rmtree(f'{W}/work/{model}', ignore_errors=True)
        shutil.rmtree(f'{W}/out/{model}', ignore_errors=True)
    return True


if __name__ == '__main__':
    main()
