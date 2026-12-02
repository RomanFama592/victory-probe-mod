# Reads a night of batches (noche-calidad.ps1 or any comun.ps1 queue) and writes one report that puts, per variant,
# the frame rate next to what the card and the process were doing and what the picture looked like:
#   - each run's report.csv (run-bench: fps, p95, CPU ms, card ms, draws, dropped per stretch);
#   - the game's log inside the plan's stretches (mod-log.txt segments): the texture queue's room / no room, its
#     memory, warnings, card lost / out of memory; with VICTORY_GPU_TIMES (diagnostics build) the card's time by
#     command, summed over the run;
#   - the batch's telemetry (telemetria.ps1) inside the same stretches: card memory used, the process's dedicated and
#     shared memory, GPU / engine loads, PCIe traffic, clocks, power, throttling, CPU;
#   - the photos (analizar-fotos.ps1 per bench: dark %, change within a pair);
#   - CPU profiles (VICTORY_PROFILE files in <out>\perfil\<time>\): symbols from <out>\pdb, the title's functions
#     from its .pdata.
# Usage: python analizar-noche.py <queue log .log> [<perfil dir>]  -> <out>\informes\<log name>.md
# Folders (environment, else the defaults of config.ps1):
#   TANDAS_OUT   what the batches wrote (default %LOCALAPPDATA%\victory\probe\tandas)
#   TANDAS_GAME  the game folder (only for CPU profiles: the title's modules)
import collections, csv, ctypes, datetime as dt, glob, os, re, shutil, statistics as st, struct, subprocess, sys

LOCAL = os.environ['LOCALAPPDATA']
TANDAS = os.environ.get('TANDAS_OUT') or os.path.join(LOCAL, r'victory\probe\tandas')
GAME = os.environ.get('TANDAS_GAME', '')
HERE = os.path.dirname(os.path.abspath(__file__))
LOGS = os.path.join(LOCAL, r'victory\logs')
MODLOG = os.path.join(LOCAL, r'victory\probe\mod-log.txt')
FOTOS = os.path.join(TANDAS, 'fotos')
UTC = dt.timezone.utc


def med(xs):
    xs = [x for x in xs if x is not None]
    return st.median(xs) if xs else None


def num(s):
    try:
        return float(s)
    except (TypeError, ValueError):
        return None


def fmt(x, d=1):
    return '' if x is None else (f'{x:.{d}f}' if isinstance(x, float) else str(x))


def utc_of(s):
    t = dt.datetime.fromisoformat(s.replace('Z', '+00:00'))
    return t if t.tzinfo else t.astimezone(UTC)  # naive = this PC's local time


# ---------- the night log: batches, their .out (bench folder) and telemetry ----------
def batches(log):
    prefix = log[:-4]
    out = collections.OrderedDict()
    for line in open(log, encoding='utf-8-sig', errors='replace'):
        m = re.match(r'^\S+ batch (\S+?):? (start|telemetry|end)\b(.*)', line)
        if not m:
            continue
        name, what, rest = m.groups()
        b = out.setdefault(name, {'name': name, 'tele': None, 'bench': None, 'end': ''})
        if what == 'telemetry':
            b['tele'] = rest.strip()
        elif what == 'end':
            b['end'] = rest.strip()
    for b in out.values():
        o = f"{prefix}-{b['name']}.out"
        if os.path.exists(o):
            for line in open(o, encoding='utf-8-sig', errors='replace'):
                m = re.match(r'^summary: (.*summary\.md)', line.strip())
                if m:
                    b['bench'] = os.path.dirname(m.group(1))
    return out


def runs_of(bench):
    md = os.path.join(bench, 'summary.md')
    rows = []
    if not os.path.exists(md):
        return rows
    for line in open(md, encoding='utf-8-sig', errors='replace'):
        c = [x.strip() for x in line.strip().strip('|').split('|')]
        if len(c) >= 7 and c[1].isdigit() and c[6].endswith('report.md'):
            rows.append({'variant': c[0], 'rep': int(c[1]), 'exe': c[2], 'switches': c[3], 'result': c[4], 'report': c[6]})
    return rows


# ---------- one run ----------
def segments_all():
    segs = []
    if os.path.exists(MODLOG):
        for line in open(MODLOG, encoding='utf-8', errors='replace'):
            m = re.match(r'^plan: segment \d+ "([^"]+)" from (\S+) to (\S+)(?:.*?runs[\\/]([^\\/]+)[\\/])?', line)
            if m:
                segs.append((m.group(1), utc_of(m.group(2)), utc_of(m.group(3)), m.group(4)))
    return segs


TS = re.compile(r'^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+)Z\s+(\w+)\s+(\S+): (.*)')
ROOM = re.compile(r"texture queue's room: (\d+) MB in use .*?= (\d+) MB against a line of (\d+) MB.*\): (no room|room)\b")
CMD = re.compile(r"card's time by command \(timing run\): ([\d.]+) ms a frame in ([\d.]+) commands a frame, the longest ([\d.]+) ms: (.*)")
KINDS = re.compile(r"card's time by command \(timing run\), all \d+ kinds together: ([\d.]+) ms a frame; by first word: (.*)")


def game_log(name, segs_all):
    path = os.path.join(LOGS, name)
    if name and not os.path.isfile(path):  # the game keeps ten logs; telemetria.ps1 copies them here
        path = os.path.join(TANDAS, 'logs-juego', name)
    r = {'room': 0, 'noroom': 0, 'inuse': [], 'warn': collections.Counter(), 'bad': collections.Counter(),
         'cmds': collections.defaultdict(list), 'kinds': [], 'first': None, 'last': None, 'segs': []}
    if not name or not os.path.isfile(path):
        return r
    lines = []
    for line in open(path, encoding='utf-8', errors='replace'):
        m = TS.match(line)
        if m:
            lines.append((dt.datetime.fromisoformat(m.group(1)[:26]).replace(tzinfo=UTC), m.group(2), m.group(3), m.group(4)))
    if not lines:
        return r
    r['first'], r['last'] = lines[0][0], lines[-1][0]
    r['segs'] = [s for s in segs_all if r['first'] <= s[1] <= r['last']]
    inside = lambda t: any(x[1] <= t <= x[2] for x in r['segs'])
    for t, lv, tgt, msg in lines:
        if re.search(r'0x8007000E|887A000[567]|device removed|lost the (GPU|device)', msg, re.I):
            r['bad'][re.sub(r'[\d.]+', 'N', msg[:80])] += 1
        if not inside(t):
            continue
        if lv in ('WARN', 'ERROR'):
            r['warn'][f"{lv} {tgt}: {re.sub(r'(0x[0-9a-f]+|\d[\d.]*)', 'N', msg[:70])}"] += 1
        m = ROOM.search(msg)
        if m:
            r['noroom' if m.group(4) == 'no room' else 'room'] += 1
            r['inuse'].append(int(m.group(2)))
        m = CMD.search(msg)
        if m:
            what = re.sub(r'\s+', ' ', m.group(4))[:160]
            r['cmds'][what].append(float(m.group(1)))
        m = KINDS.search(msg)
        if m:
            r['kinds'].append((float(m.group(1)), m.group(2)))
    return r


def report_csv(report_md):
    path = report_md[:-3] + '.csv'
    rows = []
    if os.path.exists(path):
        with open(path, encoding='utf-8-sig') as f:
            for row in csv.DictReader(f):
                if row.get('Label') != 'inicio' and num(row.get('Fps')) is not None:
                    rows.append(row)
    log = None
    if os.path.exists(report_md):
        m = re.search(r'Game log: (\S+\.log)', open(report_md, encoding='utf-8-sig', errors='replace').read())
        log = m.group(1) if m else None
    return rows, log


TELE_COLS = ['card_used_mb', 'ded_mb', 'shared_mb', 'gpu_pct', 'memctl_pct', 'eng_3d', 'eng_copy', 'eng_compute', 'rx_mbs', 'tx_mbs',
             'power_w', 'clk_gr', 'temp_c', 'cpu_pct', 'private_mb']


def tele_load(path):
    rows = []
    if path and os.path.exists(path):
        with open(path, encoding='ascii', errors='replace') as f:
            for row in csv.DictReader(f):
                try:
                    row['t'] = utc_of(row['time'])
                except ValueError:
                    continue
                rows.append(row)
    return rows


def tele_slice(rows, segs):
    got = [r for r in rows if r.get('pid') and any(x[1] <= r['t'] <= x[2] for x in segs)]
    out = {}
    for c in TELE_COLS:
        xs = [num(r.get(c)) for r in got]
        out[c] = med(xs)
        out[c + '_max'] = max([x for x in xs if x is not None], default=None)
    th = [int(r['throttle'], 16) for r in got if r.get('throttle', '').startswith('0x')]
    out['power_cap'] = 100.0 * sum(1 for x in th if x & 0x4) / len(th) if th else None
    out['thermal'] = 100.0 * sum(1 for x in th if x & 0x68) / len(th) if th else None
    out['n'] = len(got)
    return out


# ---------- photos ----------
def photos(bench):
    name = os.path.basename(bench)
    root = os.path.join(FOTOS, name)
    if not os.path.isdir(root):
        return {}, None
    if not os.path.exists(os.path.join(root, 'metricas.csv')) and os.environ.get('SIN_FOTOS') != '1':
        subprocess.run(['powershell', '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', os.path.join(HERE, 'analizar-fotos.ps1'), '-Bench', name, '-Fotos', FOTOS],
                       capture_output=True, timeout=1800)
    by = collections.defaultdict(lambda: {'dark': [], 'diff': []})
    p = os.path.join(root, 'metricas.csv')
    if os.path.exists(p):
        with open(p, encoding='utf-8-sig') as f:
            for row in csv.DictReader(f):
                if row.get('Label') in ('moving', 'inicio', ''):
                    continue
                by[row['Variant']]['dark'].append(num(row.get('Dark')))
                by[row['Variant']]['diff'].append(num(row.get('Diff')))
    return {v: {'dark': med(d['dark']), 'diff': med(d['diff'])} for v, d in by.items()}, root


# ---------- CPU profiles ----------
class Symbols:
    class SYMBOL_INFOW(ctypes.Structure):
        _fields_ = [('SizeOfStruct', ctypes.c_ulong), ('TypeIndex', ctypes.c_ulong), ('Reserved', ctypes.c_ulonglong * 2),
                    ('Index', ctypes.c_ulong), ('Size', ctypes.c_ulong), ('ModBase', ctypes.c_ulonglong), ('Flags', ctypes.c_ulong),
                    ('Value', ctypes.c_ulonglong), ('Address', ctypes.c_ulonglong), ('Register', ctypes.c_ulong), ('Scope', ctypes.c_ulong),
                    ('Tag', ctypes.c_ulong), ('NameLen', ctypes.c_ulong), ('MaxNameLen', ctypes.c_ulong), ('Name', ctypes.c_wchar * 1)]

    def __init__(self, symdir):
        self.d = ctypes.WinDLL('dbghelp.dll')
        self.h = ctypes.c_void_p(0x5EED)
        self.d.SymSetOptions(0x2 | 0x200)  # undecorate, no error boxes
        self.d.SymInitializeW.argtypes = [ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_bool]
        self.d.SymLoadModuleExW.restype = ctypes.c_ulonglong
        self.d.SymLoadModuleExW.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_ulonglong,
                                            ctypes.c_ulong, ctypes.c_void_p, ctypes.c_ulong]
        self.d.SymFromAddrW.argtypes = [ctypes.c_void_p, ctypes.c_ulonglong, ctypes.POINTER(ctypes.c_ulonglong), ctypes.c_void_p]
        self.d.SymInitializeW(self.h, symdir, False)
        self.bases, self.next, self.cache, self.pdata = {}, 0x100000000, {}, {}

    def path_of(self, mod):
        for p in [os.path.join(GAME, mod) if GAME else '', os.path.join(r'C:\Windows\System32', mod)]:
            if p and os.path.exists(p):
                return p
        if mod.startswith('victory-image-'):  # the title's image as the loader rewrote it, in the cache
            g = glob.glob(os.path.join(LOCAL, 'victory', 'cache', 'images', '*', mod))
            if g:
                return g[0]
        g = glob.glob(os.path.join(r'C:\Windows\System32\DriverStore\FileRepository\nv*', mod))
        return g[0] if g else None

    def base(self, mod):
        if mod not in self.bases:
            p = self.path_of(mod)
            b = 0
            if p and not self.is_title(mod):
                head = open(p, 'rb').read(4096)
                pe = struct.unpack_from('<I', head, 0x3c)[0]
                size = struct.unpack_from('<I', head, pe + 24 + 56)[0]  # SizeOfImage
                b = self.d.SymLoadModuleExW(self.h, None, p, None, self.next, size, None, 0) or 0
                self.next += 0x100000000
            self.bases[mod] = b
        return self.bases[mod]

    @staticmethod
    def is_title(mod):
        return mod.lower().startswith('game_') or mod.startswith('victory-image-')

    def title_fn(self, mod, rva):
        if mod not in self.pdata:
            p = self.path_of(mod)
            starts = []
            if p:
                d = open(p, 'rb').read()
                pe = struct.unpack_from('<I', d, 0x3c)[0]
                nsec = struct.unpack_from('<H', d, pe + 6)[0]
                opt = struct.unpack_from('<H', d, pe + 20)[0]
                for i in range(nsec):
                    o = pe + 24 + opt + 40 * i
                    if d[o:o + 8].rstrip(b'\0') == b'.pdata':
                        vsz, va, rsz, raw = struct.unpack_from('<IIII', d, o + 8)
                        starts = sorted(struct.unpack_from('<II', d, raw + 12 * k) for k in range(min(vsz, rsz) // 12))
            self.pdata[mod] = starts
        s = self.pdata[mod]
        lo, hi = 0, len(s) - 1
        while lo <= hi:
            m = (lo + hi) // 2
            if rva < s[m][0]:
                hi = m - 1
            elif rva >= s[m][1]:
                lo = m + 1
            else:
                return f'{mod}!fn_{s[m][0]:#x}'
        return f'{mod}+{rva:#x}'

    def name(self, frame):
        if frame in self.cache:
            return self.cache[frame]
        m = re.match(r'^(.+)\+0x([0-9a-f]+)$', frame)
        out = frame
        if m:
            mod, rva = m.group(1), int(m.group(2), 16)
            if self.is_title(mod):
                out = self.title_fn(mod, rva)
            else:
                b = self.base(mod)
                if b:
                    buf = ctypes.create_string_buffer(ctypes.sizeof(self.SYMBOL_INFOW) + 2 * 1024)
                    si = ctypes.cast(buf, ctypes.POINTER(self.SYMBOL_INFOW)).contents
                    si.SizeOfStruct = ctypes.sizeof(self.SYMBOL_INFOW)
                    si.MaxNameLen = 1000
                    disp = ctypes.c_ulonglong(0)
                    if self.d.SymFromAddrW(self.h, b + rva, ctypes.byref(disp), buf):
                        nm = ctypes.wstring_at(ctypes.addressof(si) + self.SYMBOL_INFOW.Name.offset, si.NameLen)
                        out = f'{mod.split(".")[0]}!{nm}'
        self.cache[frame] = out
        return out


def profile_report(path, syms):
    threads, stacks, phases, rounds = {}, [], collections.Counter(), 0
    for line in open(path, encoding='utf-8', errors='replace'):
        p = line.rstrip('\n').split(' ', 5)
        if p[0] == 'rounds':
            rounds = int(p[1])
        elif p[0] == 'phase':
            phases[int(p[1])] += int(p[2])
        elif p[0] == 'thread' and len(p) >= 5:
            threads[p[1]] = {'cpu': int(p[3]), 'samples': int(p[4]), 'name': p[5] if len(p) > 5 else '', 'start': p[2]}
        elif p[0] == 'stack':
            q = line.rstrip('\n').split(' ', 4)
            stacks.append((q[1], int(q[2]), int(q[3]), [f for f in q[4].split(';') if f]))
    out = [f'### {os.path.basename(path)}', '', f'{rounds} rounds. Phases of the frame when sampled (0 after a present, 1 recording lists, 2 after the first submission, 3 inside a submission): '
           + ', '.join(f'{k}: {v}' for k, v in sorted(phases.items())), '']
    out += ['| thread | name | CPU ms | samples | starts at |', '|---|---|---|---|---|']
    top = sorted(threads.items(), key=lambda kv: -kv[1]['cpu'])[:12]
    for tid, t in top:
        out.append(f"| {tid} | {t['name']} | {t['cpu']} | {t['samples']} | {syms.name(t['start'])} |")
    out.append('')
    for tid, t in top[:4]:
        self_c, incl = collections.Counter(), collections.Counter()
        total = 0
        for th, ph, n, fr in stacks:
            if th != tid or not fr:
                continue
            total += n
            names = [syms.name(f) for f in fr]
            # The innermost frame that is not a wait: the time's owner (a wait in ntdll still says where it waits).
            self_c[names[0]] += n
            for nm in set(names):
                incl[nm] += n
        if not total:
            continue
        out += [f"Thread {tid} {t['name']} ({t['cpu']} ms CPU, {total} samples). Innermost frames:", '']
        out += [f'- {100 * n / total:.1f} % {nm}' for nm, n in self_c.most_common(15)]
        out += ['', 'Functions on the stack (inclusive):', '']
        out += [f'- {100 * n / total:.1f} % {nm}' for nm, n in incl.most_common(25)]
        out.append('')
    return out


# ---------- the report ----------
def main():
    log = sys.argv[1]
    perfil = sys.argv[2] if len(sys.argv) > 2 else None
    segs_all = segments_all()
    md = [f'# Night report: {os.path.basename(log)}', '', f'Made {dt.datetime.now():%Y-%m-%d %H:%M}.', '',
          'Per variant, medians over its runs (each run: medians over the plan stretches, less the start). fps / p95 / CPU / card ms: '
          'run-bench\'s report. no room: share of the texture queue\'s 5-s lines that said no room (textures waiting: white or '
          'black). card MB: the card\'s memory in use (nvidia-smi); ded / shared: the game process\'s own card memory and the '
          'PC memory it has the card use (what did not fit in 8 GB). PCIe rx: MB/s from the PC to the card. GPU %: card busy; '
          '3D / copy: engine loads. pwr cap: share of samples held by the power limit. dark / diff: photos (near-black %, '
          'change within a 1-s pair).', '']
    for b in batches(log).values():
        md += [f"## {b['name']}", '', f"{b['end']}", '']
        if not b['bench']:
            md += ['(no bench folder found)', '']
            continue
        tele = tele_load(b['tele'])
        pics, proot = photos(b['bench'])
        per = collections.OrderedDict()
        failed = []
        cmds = collections.defaultdict(lambda: collections.defaultdict(list))
        kinds = collections.defaultdict(list)
        bad = collections.Counter()
        warns = collections.defaultdict(collections.Counter)
        for r in runs_of(b['bench']):
            rows, gl = report_csv(r['report'])
            if not rows:
                failed.append(f"{r['variant']} {r['rep']}: {r['result']}")
            g = game_log(gl, segs_all) if gl else game_log('', [])
            # The run's stretches from mod-log.txt by its folder (shots name it), whether or not its game log is kept.
            mine = [x for x in segs_all if x[3] == os.path.basename(os.path.dirname(r['report']))] or g['segs']
            t = tele_slice(tele, mine) if mine else {}
            v = per.setdefault(r['variant'], collections.defaultdict(list))
            for key, col in (('fps', 'Fps'), ('p95', 'P95Ms'), ('cpu', 'CpuMs'), ('gpu', 'GpuMs'), ('draws', 'Draws'), ('dropped', 'Dropped')):
                v[key].append(med([num(x.get(col)) for x in rows]))
            nr = g['room'] + g['noroom']
            v['noroom'].append(100.0 * g['noroom'] / nr if nr else None)
            v['inuse'].append(med(g['inuse']))
            for c in ('card_used_mb', 'card_used_mb_max', 'ded_mb', 'shared_mb', 'shared_mb_max', 'rx_mbs', 'gpu_pct', 'eng_3d', 'eng_copy',
                      'power_w', 'clk_gr', 'cpu_pct', 'power_cap', 'thermal'):
                v[c].append(t.get(c))
            for what, xs in g['cmds'].items():
                cmds[r['variant']][what].append(st.mean(xs))
            kinds[r['variant']] += g['kinds']
            bad.update({f"{r['variant']} {k}": n for k, n in g['bad'].items()})
            warns[r['variant']].update(g['warn'])
        cols = [('fps', 1), ('p95', 0), ('cpu', 1), ('gpu', 1), ('dropped', 0), ('noroom', 0), ('card_used_mb_max', 0), ('ded_mb', 0),
                ('shared_mb_max', 0), ('rx_mbs', 0), ('gpu_pct', 0), ('eng_3d', 0), ('eng_copy', 0), ('power_w', 0), ('power_cap', 0), ('cpu_pct', 1)]
        heads = ['fps', 'p95 ms', 'CPU ms', 'card ms', 'dropped', 'no room %', 'card MB max', 'ded MB', 'shared MB max', 'PCIe rx', 'GPU %',
                 '3D %', 'copy %', 'W', 'pwr cap %', 'CPU %']
        md += ['| variant | runs | ' + ' | '.join(heads) + ' | dark % | diff |', '|' + '---|' * (len(heads) + 4)]
        for name, v in per.items():
            p = pics.get(name, {})
            md.append(f'| {name} | {len([x for x in v["fps"] if x is not None])} | ' + ' | '.join(fmt(med(v[c]), d) for c, d in cols)
                      + f" | {fmt(p.get('dark'), 2)} | {fmt(p.get('diff'), 2)} |")
        md.append('')
        if failed:
            md += ['Runs without numbers: ' + '; '.join(failed), '']
        if bad:
            md += ['Card lost / out of memory lines: ' + '; '.join(f'{k} x{n}' for k, n in bad.most_common(8)), '']
        for name, c in warns.items():
            if c:
                md += [f'Warnings in the stretches, {name}: ' + '; '.join(f'{k} x{n}' for k, n in c.most_common(4)), '']
        if proot:
            md += [f'Photos and contact sheets: {proot}', '']
        for name in cmds:
            md += [f'### Card time by command, {name} (VICTORY_GPU_TIMES, ms a frame, mean over the 5-s reports)', '']
            if kinds[name]:
                md += [f'All commands: {st.median([k[0] for k in kinds[name]]):.1f} ms a frame. By first word (last report): {kinds[name][-1][1][:400]}', '']
            top = sorted(cmds[name].items(), key=lambda kv: -st.mean(kv[1]))[:20]
            md += [f'- {st.mean(xs):.2f} ms: {what}' for what, xs in top]
            md.append('')
    if perfil and os.path.isdir(perfil):
        md += ['## CPU profiles (VICTORY_PROFILE)', '']
        symdir = os.path.join(perfil, 'sym')
        os.makedirs(symdir, exist_ok=True)
        # The profiler exists only in diagnostics builds: the profiled exe is usually victory-r-diag.exe. Its .pdb (all
        # are named victory.pdb inside the exe, so one per folder) comes from tandas\pdb\<exe>.pdb.
        texts = ''.join(open(f, encoding='utf-8', errors='replace').read(200000) for f in glob.glob(os.path.join(perfil, '*.txt')))
        exe = next((m for m in re.findall(r'(victory-[\w-]+)\.exe\+', texts)), 'victory-r-main')
        pdb = os.path.join(TANDAS, 'pdb', exe + '.pdb')
        if os.path.exists(pdb):
            shutil.copy(pdb, os.path.join(symdir, 'victory.pdb'))
        syms = Symbols(symdir)
        for f in sorted(glob.glob(os.path.join(perfil, '*.txt'))):
            md += profile_report(f, syms)
    os.makedirs(os.path.join(TANDAS, 'informes'), exist_ok=True)
    out = os.path.join(TANDAS, 'informes', os.path.basename(log)[:-4] + '.md')
    open(out, 'w', encoding='utf-8').write('\n'.join(md) + '\n')
    print(out)


if __name__ == '__main__':
    main()
