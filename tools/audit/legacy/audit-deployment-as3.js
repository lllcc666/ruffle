// Read-only input files, write only caller-owned summaries through the OPS API.
// This helper does not run AVM2 code, game clients, network calls, or tests.
return (() => {
    const revision = /^[0-9a-f]{64}$/;
    const stableInputs = {
        'tools/audit-swf-tags.js': 'fe85b5d35c0b1d338e411b5c9f7683d3cb733bf85e3f74251ffecf7505c71298',
        'tools/audit-avm2-abc.js': 'a20f24d31c82adbdddc16d1ae32e0330978ff4aeb26ed0ab8d6fffc38a50ed33',
        'docs/as3-swf-inventory.tsv': 'db9ec2dbeabf710a35f12a2708e3405b4d5c9edaddb95390ab2a581159dfe880',
    };
    const pathKey = (s) => s.replace(/\\/g, '/').toLowerCase();
    const validOutput = (p) => /^docs\/as3-(?:abc|api)-[a-z0-9-]+\.tsv$/.test(p);
    function ok(o) {
        if (o.status !== 'completed' && o.status !== 'partial') throw Error(o.error?.message ?? o.status);
        return o.data;
    }
    function recover(lines, sha) {
        for (const sep of ['\n', '\r\n']) for (const tail of ['', sep]) for (const bom of ['', '\ufeff']) {
            const txt = bom + lines.join(sep) + tail;
            if (createHash('sha256').update(txt).digest('hex') === sha) return txt;
        }
        throw Error('Could not reconstruct verified text bytes');
    }
    async function read(path, absent = false) {
        let offset = 1, sha;
        const lines = [];
        for (;;) {
            const o = await tools.ops_read_files({ files: [{ path, offset, limit: 900 }] });
            if (absent && offset === 1 && o.data?.items?.[0]?.error?.code === 'NOT_FOUND') return { sha: 'absent', lines };
            const file = ok(o).items?.[0];
            if (!file || file.error || !revision.test(file.revision) || sha && sha !== file.revision) throw Error(path + ': source changed or read failed');
            sha = file.revision;
            for (const l of file.items ?? []) {
                // The worker may return an in-line preview of the next row at a page boundary. Do not consume it.
                if (l.truncatedInLine) {
                    if (file.nextOffset !== l.line) throw Error(path + ': truncated line has no exact continuation');
                    break;
                }
                if (l.line !== lines.length + 1) throw Error(path + ': noncontiguous source pages');
                lines.push(l.text);
            }
            if (file.complete) break;
            if (!file.nextOffset || file.nextOffset !== lines.length + 1 || file.nextOffset <= offset) throw Error(path + ': invalid continuation');
            offset = file.nextOffset;
        }
        if (stableInputs[path] && stableInputs[path] !== sha) throw Error(path + ': audited source version differs');
        return { sha, lines };
    }
    function parseMap(lines, columns) {
        const map = new Map();
        for (const l of lines.slice(1)) {
            if (!l) continue;
            const t = l.split('\t'), k = pathKey(t[0]);
            if (t.length < columns || map.has(k)) throw Error('malformed TSV or repeated path');
            map.set(k, t);
        }
        return map;
    }
    async function sizes(query) {
        // Bounded targeted enumeration; do not read all 7168 rows for a small subset.
        if (query) {
            const data = ok(await tools.ops_grep({ pattern: query, glob: ['docs/as3-swf-inventory.tsv'], limit: 100 }));
            if (!data.scanComplete || data.matchedTotal !== data.items?.length || data.items.some(l => l.truncatedInLine)) throw Error('partial size selection');
            return parseMap(['header', ...data.items.map(l => l.text)], 5);
        }
        return parseMap((await read('docs/as3-swf-inventory.tsv')).lines, 5);
    }
    const refFields = ['path', 'sha', 'name', 'kind', 'confidence', 'reach', 'abc', 'container', 'tagOffset', 'tagCode', 'owner', 'method', 'pc', 'opcode', 'count'];
    const clean = (x) => String(x ?? '').replace(/[\x00-\x1f\x7f]/g, ' ');
    function refLine(value, r) {
        return [value.path, value.sha, r.name, r.kind, r.confidence, r.reach, r.abc, r.container, r.offset, r.code, r.owner, r.method, r.pc, r.op, r.count].map(clean).join('\t');
    }
    async function scan({ tagLedgers, selected, sizeQuery, limitFiles = 12, limitPages = 106, laneCount = 3, watchPaths = [] }) {
        if (!Array.isArray(tagLedgers) || tagLedgers.some(p => !/^docs\/as3-swf-tags-[a-z0-9-]+\.tsv$/.test(p))) throw Error('Only inventoried tag inputs are permitted');
        const [swfCode, abcCode, inventory, tagReads] = await Promise.all([
            read('tools/audit-swf-tags.js'), read('tools/audit-avm2-abc.js'), sizes(sizeQuery), Promise.all(tagLedgers.map(p => read(p))),
        ]);
        const scanner = new Function(recover(abcCode.lines, abcCode.sha))();
        const swf = scanner.attach(recover(swfCode.lines, swfCode.sha), tools, inflateSync, createHash);
        const tags = parseMap(['header', ...tagReads.flatMap(f => f.lines.slice(1))], 22);
        const desired = selected?.map(pathKey) ?? [...tags.keys()];
        const targets = [], deferred = [];
        let demand = 0;
        for (const key of desired) {
            const i = inventory.get(key), t = tags.get(key);
            if (!i || !t || !revision.test(t[1]) || key !== pathKey(i[0])) throw Error('No matching deployed input: ' + key);
            const n = Number(i[1]), pages = Math.ceil(n / 30400);
            if (!Number.isSafeInteger(n) || n < 0) throw Error('Invalid size in inventory: ' + key);
            if (!Number(t[7]) && !Number(t[13])) {
                targets.push({ path: i[0], n, t, skip: true });
            } else if (targets.length >= limitFiles || pages + demand > limitPages) {
                deferred.push({ path: i[0], pages });
            } else {
                targets.push({ path: i[0], n, t }); demand += pages;
            }
        }
        const q = [...targets], rows = [], all = [], refRows = [];
        const todo = new Map();
        for (const x of targets) if (!x.skip && !todo.has(x.t[1])) todo.set(x.t[1], x);
        const cache = new Map(), queue = [...todo.values()];
        const lanes = Math.max(1, Math.min(5, laneCount));
        await Promise.all(Array.from({ length: Math.min(lanes, queue.length) }, async () => {
            while (queue.length) {
                const candidate = queue.shift();
                const x = await scanner.readOne(swf, candidate.path, candidate.n);
                if (x.sha !== candidate.t[1] || x.classification !== candidate.t[5] || x.abc - x.embeddedAbc !== Number(candidate.t[7])) throw Error('Tag ledger or byte sequence changed: ' + candidate.path);
                cache.set(x.sha, x);
            }
        }));
        const wants = new Set(watchPaths.map(pathKey));
        for (const t of q) {
            const x = t.skip ? { path: t.path, sha: t.t[1], classification: t.t[5], abc: 0, embeddedAbc: 0, structureComplete: 0,
                warningCount: t.t[21] ? 1 : 0, warnings: t.t[21] || '', refs: [] } : { ...cache.get(t.t[1]), path: t.path };
            rows.push(scanner.row(x));
            if (!wants.size || wants.has(pathKey(t.path))) for (const r of x.refs) {
                // Retain every matched runtime-qualified site group and watched but unbound member group.
                if (r.name.startsWith('flash.') || r.confidence === 'member-receiver-unresolved') refRows.push(refLine(x, r));
            }
            all.push({ ...x, refs: undefined });
        }
        return { fields: scanner.fields, rows, refFields, refRows, all, deferred, demand, distinctScans: todo.size, tagRevisions: tagReads.map(f => f.sha) };
    }
    async function writeBatch(path, fields, rows, references = false) {
        if (!validOutput(path)) throw Error('Outside the static audit output scope: ' + path);
        const old = await read(path, true), head = fields.join('\t');
        if (old.sha !== 'absent' && old.lines[0] !== head) throw Error(path + ': ledger schema changed');
        const key = (l) => {
            const t = l.split('\t');
            return references ? [pathKey(t[0]), ...t.slice(2, 6)].join('\t') : pathKey(t[0]);
        };
        const out = new Map();
        for (const r of [...old.lines.slice(1), ...rows]) {
            if (!r) continue;
            const k = key(r), prev = out.get(k);
            if (prev && prev !== r) throw Error(path + ': conflicting row for ' + k);
            out.set(k, r);
        }
        const next = [head, ...Array.from(out).sort(([a],[b]) => a.localeCompare(b, 'en')).map(([,v]) => v)].join('\n') + '\n';
        if (Buffer.byteLength(next) >= 1_900_000) throw Error(path + ': shard ledger before the OPS write limit');
        const newRevision = createHash('sha256').update(next).digest('hex');
        if (newRevision === old.sha) return { status: 'completed', rows: out.size, revision: old.sha, noChange: true };
        const w = await tools.ops_write_file({ path, expectedRevision: old.sha, content: next });
        if (w.status !== 'completed' || w.data.revision !== newRevision) throw Error(path + ': save did not complete: ' + (w.error?.message ?? w.status));
        return { status: w.status, rows: out.size, revision: newRevision };
    }
    return { scan, writeBatch, read };
})();
