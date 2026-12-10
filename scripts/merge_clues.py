#!/usr/bin/env python3
"""Merge analyst clues (docs/clues_server.json) into repo clues_server.json.

Size conversion rule (soft filter, from PUC 5.1 -O2 line count -> x86-64 bytes):
    min = max(8, int(loc * 3.5))
    max = max(min + 8, loc * 18)
Rationale: observed size/loc ratio on the 20 already-known server symbols is
~3.9..17.2; this range [3.5x,18x] covers the observed spread without letting size alone
decide a symbol. It is only a filter after landmark/callgraph clues.

No RVA is written: only strings, name references, size ranges, immediates.
C2/M not already covered by the existing 20 entries become placeholders
(hint=needs_reference_impl) so they count but do not participate in resolution.
"""
import json
from pathlib import Path

import argparse
ap = argparse.ArgumentParser()
ap.add_argument('--analyst', default='/home/jerry/source/DST-luaJIT-rs/docs/clues_server.json')
ap.add_argument('--existing', default='clues_server.json')
ap.add_argument('--out', default='clues_server.json')
args = ap.parse_args()
analyst_path = Path(args.analyst)
existing_path = Path(args.existing)
out_path = Path(args.out)

analyst = json.load(open(analyst_path, encoding='utf-8'))['apis']
existing_file = json.load(open(existing_path, encoding='utf-8'))
existing_entries = {e['name']: e for e in existing_file['entries'] if e['name'] not in ('index2adr_internal', 'pushlstring_internal')}
internal_entries = [e for e in existing_file['entries'] if e['name'] in ('index2adr_internal', 'pushlstring_internal')]

target_tiers = {'A', 'B', 'C1'}
active_names = set(existing_entries) | {n for n, v in analyst.items() if v['tier'] in target_tiers}
internal_names = {'index2adr_internal', 'pushlstring_internal'}
resolvable = active_names | internal_names
strong_names = set(existing_entries) | internal_names | {n for n, v in analyst.items() if v['tier'] == 'A'}

def size_for(loc):
    if not loc or loc <= 0:
        return None
    lo = max(8, loc * 3)
    hi = max(lo + 8, loc * 20 + 32)
    return {'min': lo, 'max': hi}

def convert(name, a):
    pivots = []
    for n in a.get('pivot_calls', []):
        if n == 'index2adr':
            n = 'index2adr_internal'
        if n in resolvable and n != name and n not in pivots:
            pivots.append(n)
    calls = []
    if pivots:
        calls = pivots
    else:
        raw = [('index2adr_internal' if n == 'index2adr' else n) for n in a.get('calls', [])]
        strong = [n for n in raw if n in strong_names and n != name]
        usable = [n for n in raw if n in resolvable and n != name]
        chosen = strong if strong else usable[:1]
        for n in chosen:
            if n not in calls:
                calls.append(n)
    by = []
    for n in a.get('called_by', []):
        if n in strong_names and n != name and n not in by:
            by.append(n)
    landmarks = list(a.get('landmarks', []))
    entry = {
        'name': name,
        'tier': a['tier'],
        'landmarks': landmarks,
        'must_call': calls,
        'must_be_called_by': by,
    }
    size = size_for(a.get('loc'))
    if size:
        entry['size'] = size
    if landmarks:
        entry['hint'] = 'landmark'
    elif calls or by:
        entry['hint'] = 'callgraph'
    else:
        entry['hint'] = 'pattern'
    return entry

entries = []
# Existing v2 entries take precedence: preserve their exact clues/hint so the
# original 20 RVAs stay identical; attach analyst tier when available.
for name, e in existing_entries.items():
    if name in internal_names:
        continue
    new = dict(e)
    new['tier'] = analyst.get(name, {}).get('tier', 'existing')
    entries.append(new)

# Analyst A/B/C1 new entries.
for name, a in analyst.items():
    if a['tier'] not in target_tiers:
        continue
    if name in existing_entries:
        continue
    entries.append(convert(name, a))

# C2/M placeholders, unless the name is already covered by an existing v2 clue.
for name, a in analyst.items():
    if a['tier'] not in {'C2', 'M'}:
        continue
    if name in existing_entries:
        continue
    entries.append({
        'name': name,
        'tier': a['tier'],
        'hint': 'needs_reference_impl',
    })

entries.extend(internal_entries)
entries.sort(key=lambda e: e['name'])
out = {'format_version': 1, 'entries': entries}
out_path.write_text(json.dumps(out, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
print('entries', len(entries), 'targets', sum(1 for e in entries if e.get('tier') in target_tiers),
      'placeholders_c2', sum(1 for e in entries if e.get('tier') == 'C2' and e.get('hint') == 'needs_reference_impl'),
      'placeholders_m', sum(1 for e in entries if e.get('tier') == 'M' and e.get('hint') == 'needs_reference_impl'))
