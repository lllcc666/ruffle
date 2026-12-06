// Read-only AS3 reachability follow-up for failures in the strict inventory CFG.
// This helper reports static branch edges; it never runs the method or replaces AVM2 verification.
// No disk access except the OPS readers given by the caller; no mutation at any stage.
return (() => {
    'use strict';
    const abcPin = 'a20f24d31c82adbdddc16d1ae32e0330978ff4aeb26ed0ab8d6fffc38a50ed33';
    const swfPin = 'fe85b5d35c0b1d338e411b5c9f7683d3cb733bf85e3f74251ffecf7505c71298';
    const header = ['deployment_path', 'sha256', 'inventory_anchor', 'abc_index', 'container', 'abc_body_offset', 'method', 'owner', 'code_bytes', 'exception_entries', 'entry_op_count', 'handler_only_op_count', 'invalid_branch_edges_json', 'classification', 'strict_cfg_reason'];
    const noFallthrough = new Set([0x03, 0x10, 0x1b, 0x47, 0x48]);
    const text = value => String(value).replace(/[\t\r\n]/g, ' ');
    function replaceOne(s, old, next) {
        const at = s.indexOf(old);
        if (at < 0 || s.indexOf(old, at + old.length) !== -1) throw Error('Pinned ABC insertion anchor mismatch');
        return s.slice(0, at) + next + s.slice(at + old.length);
    }
    function classify(length, exceptions, result) {
        const ins = result.ins, byPc = new Map(ins.map((x, i) => [x.pc, i]));
        const invalid = [];
        for (const x of ins) {
            for (const target of new Set(x.branch)) {
                if (!byPc.has(target)) invalid.push({pc:x.pc, op:x.mnemonic, target, type:target === length ? 'method-end' : target < 0 || target > length ? 'outside-body' : 'non-instruction-byte'});
            }
        }
        if (result.cfgError !== 'branch target is not an instruction boundary' || !invalid.length || !byPc.has(0) ||
            ins.length * exceptions.length > 6000000 || exceptions.some(x => x.from > x.to || x.to > length || !byPc.has(x.target))) {
            return {entry:'', handler:'', invalid, classification:'unclassified'};
        }
        const visited = new Uint8Array(ins.length), todo = [];
        let invalidFallthrough = false;
        function queue(pc, mode, fallthrough = false) {
            const ix = byPc.get(pc);
            if (ix === undefined) { if (fallthrough) invalidFallthrough = true; return; }
            if (!(visited[ix] & mode)) { visited[ix] |= mode; todo.push([ix,mode]); }
        }
        queue(0,1);
        for (let cursor = 0; cursor < todo.length; cursor++) {
            const [ix,mode] = todo[cursor], x = ins[ix];
            for (const target of x.branch) queue(target,mode);
            if (!noFallthrough.has(x.op)) queue(x.next,mode,true);
            // Deliberate over-approximation: any protected reachable instruction may enter a handler.
            for (const e of exceptions) if (e.from <= x.pc && x.pc < e.to) queue(e.target,2);
        }
        let entry = 0, handler = 0;
        for (const v of visited) { if (v&1) entry++; else if (v&2) handler++; }
        for (const x of invalid) {
            const mode = visited[byPc.get(x.pc)];
            x.reach = ['not-reached-by-overapprox','entry-may-reach','handler-may-reach','entry-and-handler-may-reach'][mode];
        }
        const classification = invalidFallthrough ? 'unclassified-reachable-fallthrough' : invalid.some(x => x.reach !== 'not-reached-by-overapprox') ? 'may-reach-invalid-target' : 'unreachable-branch-in-linear-decode';
        return {entry,handler,invalid,classification};
    }
    async function digest(value) {
        return Buffer.from(await globalThis.crypto.subtle.digest('SHA-256', typeof value === 'string' ? new TextEncoder().encode(value) : value)).toString('hex');
    }
    async function inflate(bytes, {maxOutputLength}) {
        const input = new ReadableStream({start(c) { c.enqueue(bytes); c.close(); }});
        const r = input.pipeThrough(new DecompressionStream('deflate')).getReader();
        let size = 0;
        const chunks = [];
        try {
            for (;;) {
                const next = await r.read();
                if (next.done) return Buffer.concat(chunks,size);
                size += next.value.byteLength;
                if (size > maxOutputLength) { await r.cancel(); throw Error('SWF expanded past audit limit'); }
                chunks.push(next.value);
            }
        } finally { r.releaseLock(); }
    }
    async function attach(abcSource, swfSource, ops) {
        const [ah,sh] = await Promise.all([digest(abcSource),digest(swfSource)]);
        if (ah !== abcPin || sh !== swfPin) throw Error('Audit adapter differs from pinned source');
        let src = replaceOne(abcSource,'function scanAbc(bytes, record) {','function scanAbc(bytes, record, report) {');
        src = replaceOne(src,'if (result.cfgError) {','if (result.cfgError) {\n                    report(index, methods[index].owner, code.length, exceptions, result);');
        src = replaceOne(src,'return { attach, readOne, fields, row };','return { scanAbc };');
        const scanner = new Function(src)();
        let reader = replaceOne(swfSource, 'function tagReport(bytes, depth = 0)', "async function tagReport(bytes, depth = 0, inspect, container = 'root')");
        reader = replaceOne(reader, 'body = inflateSync(', 'body = await inflate(');
        reader = replaceOne(reader, 'result.abcBytes += stop - abc;', 'result.abcBytes += stop - abc;\n                    inspect?.(body.subarray(abc, stop), { container, offset: abc, code });');
        reader = replaceOne(reader, 'const nested = tagReport(payload, depth + 1);', "const nested = await tagReport(payload, depth + 1, inspect, container + '/' + start);");
        reader = replaceOne(reader, 'async function readOne(path, knownBytes)', 'async function readOne(path, knownBytes, inspect)');
        reader = replaceOne(reader, "createHash('sha256').update(bytes).digest('hex') !== sha", '(await digest(bytes)) !== sha');
        reader = replaceOne(reader, '...tagReport(bytes) };', '...await tagReport(bytes, 0, inspect) };');
        const swf = new Function('tools','inflate','digest',reader)(ops,inflate,digest);
        async function scan({path, size, revision, baseline, anchor}) {
            if (!path.startsWith('D:/new-molehero/Client/') || !path.endsWith('.swf') || path.split('/').includes('..') || !/^[0-9a-f]{64}$/.test(revision) ||
                !Number.isSafeInteger(size) || size <= 0 || baseline.length !== 5 || baseline.some(x => !Number.isSafeInteger(x))) throw Error('Invalid deployed input identity');
            let abc = 0, structurallyComplete = 0, decoded = 0, cfg = 0, embedded = 0;
            const rows = [];
            const movie = await swf.readOne(path, size, (payload, tag) => {
                abc++;
                if (tag.container !== 'root') embedded++;
                const a = scanner.scanAbc(payload, () => {}, (index, owner, length, exceptions, result) => {
                    const o = classify(length,exceptions,result);
                    rows.push([path,revision,anchor,abc,tag.container,tag.offset,index,owner,length,exceptions.length,o.entry,o.handler,JSON.stringify(o.invalid),o.classification,result.cfgError].map(text).join('\t'));
                });
                structurallyComplete += +a.structurallyComplete;
                decoded += a.decoded;
                cfg += a.cfg;
            });
            const found = [abc,embedded,structurallyComplete,decoded,cfg];
            if (movie.sha !== revision || movie.classification === 'unparsed' || found.some((x,i) => x !== baseline[i]) || rows.length !== decoded - cfg) {
                throw Error('Inventory mismatch for '+path+': '+JSON.stringify(found)+' / '+JSON.stringify(baseline)+' / '+movie.warnings);
            }
            return rows;
        }
        return {scan};
    }
    async function prepare(ops) {
        const ranges = [
            ...Array.from({length:3},(_,i) => ({path:'tools/audit-avm2-abc.js',offset:i*178+1,limit:178})),
            {path:'tools/audit-swf-tags.js',offset:1,limit:179}
        ];
        const pages = await Promise.all(ranges.map(async x => {
            const o = await ops.ops_read_files({files:[x]});
            if (o.status !== 'completed' && o.status !== 'partial') throw Error(o.error?.message ?? o.status);
            const f = o.data.items?.[0];
            if (!f || f.error || f.items?.length !== x.limit) throw Error('Pinned source page incomplete at '+x.path+':'+x.offset);
            if (f.items.some((l,i) => l.line !== x.offset + i || l.truncatedInLine)) throw Error('Pinned source page discontinuity');
            return f;
        }));
        async function reconstruct(fs, pin) {
            if (!fs.at(-1)?.complete || fs.some(f=>f.revision!==pin)) throw Error('Pinned source revision changed');
            const lines = fs.flatMap(f=>f.items.map(l=>l.text));
            for (const sep of ['\n','\r\n']) for (const tail of ['',sep]) for (const bom of ['','\ufeff']) {
                const text = bom + lines.join(sep) + tail;
                if (await digest(text) === pin) return text;
            }
            throw Error('Pinned source text did not reproduce bytes');
        }
        const [abc,swf] = await Promise.all([reconstruct(pages.slice(0,3),abcPin),reconstruct(pages.slice(3),swfPin)]);
        return attach(abc,swf,ops);
    }
    return {header,prepare,digest};
})();
