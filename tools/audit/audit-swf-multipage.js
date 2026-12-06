// Read-only SWF analysis support for OPS hex inputs over the program dispatch limit.
// Stage only an exclusive input's prefix; never print stage content. Remove all
// receipts by revision in the consuming program, even after an unsuccessful scan.
return (() => {
    const pageRows = 1900, pageBytes = 16 * pageRows, stageBytes = 72_000;
    const stagePages = 50; // At most 2,026,699 UTF-8 bytes when serialized.
    const helperHash = 'fe85b5d35c0b1d338e411b5c9f7683d3cb733bf85e3f74251ffecf7505c71298';
    const shaPattern = /^[0-9a-f]{64}$/;
    const sha256 = (value) => createHash('sha256').update(value).digest('hex');
    const fail = (msg) => { throw Error(msg); };
    const pageStart = (index) => index * pageBytes;
    const sourcePages = (input) => Math.ceil(input.size / pageBytes);
    const rangeBytes = (input, first, count) => Math.min(input.size, pageStart(first + count)) - pageStart(first);
    function checkInput({path, size, sha}) {
        if (!/^D:\/new-molehero\/Client\/res\/[A-Za-z0-9_./-]+\.swf$/.test(path) || path.split('/').includes('..') ||
            !Number.isSafeInteger(size) || size <= 0 || !shaPattern.test(sha)) fail('invalid inventoried deployment input');
    }
    function expect(result, op, partial = false) {
        if (result.status !== 'completed' && !(partial && result.status === 'partial')) {
            fail(op + ': ' + (result.error?.code || result.status));
        }
        if (!result.data || result.data.error) fail(op + ': missing data or per-file error');
        return result.data;
    }
    async function inBatches(count, cb, width = 8) {
        for (let at = 0; at < count; at += width) {
            const hits = await Promise.allSettled(Array.from({ length: Math.min(width, count - at) }, (_, n) => cb(at + n)));
            const bad = hits.find((r) => r.status === 'rejected');
            if (bad) throw bad.reason;
        }
    }
    async function sourcePage(input, index) {
        const start = pageStart(index), end = Math.min(input.size, start + pageBytes);
        if (start >= end || !Number.isSafeInteger(index) || index < 0) fail('invalid source page index');
        const result = await tools.ops_inspect_local_file({ path: input.path, view: 'hex', offset: 1 + start / 16, limit: pageRows });
        const data = expect(result, 'source hex page ' + index, true);
        if (data.bytes !== input.size || data.revision !== input.sha) fail('size or SHA changed on source page ' + index);
        const bytes = Buffer.alloc(end - start);
        let at = start;
        for (const cell of data.items || []) {
            if (cell.view !== 'hex' || cell.offset !== at || typeof cell.text !== 'string' || cell.truncatedInLine) {
                fail('noncontiguous source page ' + index);
            }
            const hex = cell.text.replace(/\s/g, '');
            if (!/^(?:[0-9a-f]{2})+$/i.test(hex) || hex.length / 2 > end - at) fail('invalid hex on source page ' + index);
            const len = bytes.write(hex, at - start, 'hex');
            if (len !== hex.length / 2) fail('incomplete hex on source page ' + index);
            at += len;
        }
        if (at !== end) fail('short read on source page ' + index);
        if (end < input.size && (data.complete || data.nextOffset !== 1 + end / 16)) fail('invalid hex continuation');
        if (end === input.size && !data.complete) fail('hex read did not reach EOF');
        return bytes;
    }
    function stagePath(input, first) {
        return 'docs/.as3-swf-large-stage-' + input.path.slice('D:/new-molehero/Client/res/'.length)
            .replace(/\//g, '-') + '-' + first + '.b64.tmp';
    }
    async function stage(input, first, count) {
        checkInput(input);
        if (!Number.isSafeInteger(first) || first < 0 || !Number.isSafeInteger(count) || count < 1 ||
            count > stagePages || first + count > sourcePages(input)) fail('invalid stage span');
        const path = stagePath(input, first), raw = Buffer.alloc(rangeBytes(input, first, count));
        await inBatches(count, async (n) => (await sourcePage(input, first + n)).copy(raw, n * pageBytes));
        const lines = [];
        for (let at = 0; at < raw.length; at += stageBytes) lines.push(raw.subarray(at, at + stageBytes).toString('base64'));
        const content = lines.join('\n') + '\n';
        const revision = sha256(content);
        let confirmed;
        try {
            const data = expect(await tools.ops_write_file({ path, content, expectedRevision: 'absent' }), 'write temporary stage');
            if (data.revision !== revision || data.bytes !== Buffer.byteLength(content) || data.lineCount !== lines.length) {
                fail('stage write receipt disagrees with local hash or bounds');
            }
            confirmed = true;
            return { path, first, count, rawBytes: raw.length, lines: lines.length, revision, rawSha: sha256(raw) };
        } finally {
            if (!confirmed) {
                const observed = expect(await tools.ops_stat({ path }), 'reconcile failed stage write');
                if (observed.exists && observed.revision === revision) {
                    expect(await tools.ops_remove({ path, expectedRevision: revision }), 'remove incomplete stage write');
                } else if (observed.exists) {
                    fail('unrecognized stage path retained; ' + path + ' revision ' + observed.revision);
                }
            }
        }
    }
    function validateReceipt(input, part) {
        const rawBytes = rangeBytes(input, part.first, part.count);
        if (!Number.isSafeInteger(part.first) || part.first < 0 || !Number.isSafeInteger(part.count) ||
            part.count < 1 || part.count > stagePages || part.first + part.count > sourcePages(input) ||
            part.path !== stagePath(input, part.first) || part.rawBytes !== rawBytes ||
            part.lines !== Math.ceil(rawBytes / stageBytes) || !shaPattern.test(part.revision) ||
            !shaPattern.test(part.rawSha)) fail('invalid temporary stage receipt');
    }
    async function cleanup(input, parts) {
        checkInput(input);
        for (const part of parts) validateReceipt(input, part);
        const result = await Promise.allSettled(parts.map(async ({path, revision}) => {
            const data = expect(await tools.ops_remove({ path, expectedRevision: revision }), 'remove temporary stage');
            if (data.changed !== 1) fail('no removal confirmed');
            return path;
        }));
        return result.map((r, i) => ({ path: parts[i].path, removed: r.status === 'fulfilled',
            ...(r.status === 'rejected' ? { error: String(r.reason?.message || r.reason).slice(0, 160) } : {}) }));
    }
    async function collect(input, parts) {
        checkInput(input);
        let first = 0;
        const staged = [];
        for (const part of parts) {
            validateReceipt(input, part);
            if (part.first !== first) fail('stage receipts do not provide a contiguous prefix');
            for (let n = 0; n < part.lines; n++) staged.push({part, n});
            first += part.count;
        }
        const remaining = sourcePages(input) - first;
        if (staged.length + remaining + parts.length + 6 > 128) fail('final byte collection would exceed reserved dispatch budget');
        const bytes = Buffer.alloc(input.size);
        await inBatches(staged.length + remaining, async (i) => {
            if (i >= staged.length) {
                const index = first + i - staged.length;
                (await sourcePage(input, index)).copy(bytes, pageStart(index));
                return;
            }
            const { part, n } = staged[i];
            // The read-only diff tool can return an intact 96,000-character old line.
            // Its empty proposed content is never published. Check old revision/row
            // and canonical base64 before using any captured data.
            const data = expect(await tools.ops_diff({ path: part.path, content: '', offset: n, limit: 1 }), 'diff stage row', true);
            const item = data.items?.[0], wanted = Math.min(stageBytes, part.rawBytes - n * stageBytes);
            const base64 = typeof item?.text === 'string' && item.text.endsWith('\n') ? item.text.slice(0, -1) : item?.text;
            if (data.before?.revision !== part.revision || data.before.lineCount !== part.lines ||
                data.hunk?.startLine !== 1 || data.hunk.removed !== part.lines || data.hunk.added !== 0 || data.items?.length !== 1 ||
                item?.kind !== 'remove' || item.line !== n + 1 || item.truncatedInLine || typeof item.text !== 'string' ||
                base64.length !== 4 * Math.ceil(wanted / 3) || !/^[A-Za-z0-9+/]+={0,2}$/.test(base64)) fail('invalid or truncated diff stage row');
            const raw = Buffer.from(base64, 'base64');
            if (raw.length !== wanted || raw.toString('base64') !== base64) fail('invalid stage encoding');
            raw.copy(bytes, pageStart(part.first) + n * stageBytes);
        });
        for (const part of parts) {
            if (sha256(bytes.subarray(pageStart(part.first), pageStart(part.first) + part.rawBytes)) !== part.rawSha) {
                fail('temporary prefix disagrees with original source bytes');
            }
        }
        if (sha256(bytes) !== input.sha) fail('complete SHA disagrees with the source revision');
        const source = expect(await tools.ops_stat({ path: input.path }), 'verify final source state');
        if (!source.exists || source.revision !== input.sha || source.bytes !== input.size) fail('source changed after collection');
        return bytes;
    }
    function attach(input, bytes, original, abc) {
        checkInput(input);
        if (bytes.length !== input.size || sha256(bytes) !== input.sha) fail('parser attachment received unverified source bytes');
        if (sha256(original) !== helperHash) fail('validated SWF reader revision changed');
        // Satisfy the original reader's byte/offset/revision checks from an already
        // confirmed snapshot. No method bodies execute; attach() parses ABC only.
        const memoryOps = { ops_inspect_local_file: async ({path, view, offset, limit}) => {
            if (path !== input.path || view !== 'hex' || offset !== 1 || limit !== pageRows) fail('unexpected snapshot reader request');
            return { status: 'completed', data: { bytes: bytes.length, revision: input.sha, complete: true,
                items: [{ view: 'hex', offset: 0, text: bytes.toString('hex') }] } };
        } };
        const tags = new Function('tools', 'inflateSync', 'createHash', original)(memoryOps, inflateSync, createHash);
        const methodReader = abc ? abc.attach(original, memoryOps, inflateSync, createHash) : undefined;
        return { fields: tags.fields, row: tags.row, tag: () => tags.readOne(input.path, input.size),
            methods: methodReader ? () => abc.readOne(methodReader, input.path, input.size) : undefined };
    }
    async function readSource(path, expected, limit) {
        const data = expect(await tools.ops_inspect_local_file({path, limit}), 'read ' + path);
        if (!data.complete || data.revision !== expected || data.items?.length !== data.lineCount ||
            data.items?.some((x, i) => x.line !== i + 1 || x.truncatedInLine)) fail('unverified source text ' + path);
        const text = data.items.map(x => x.text).join('\n') + '\n';
        if (sha256(text) !== expected) fail('source text bytes disagree with revision ' + path);
        return text;
    }
    async function summarize(input, parts) {
        const output = 'docs/as3-swf-tags-large.tsv';
        let removed;
        let tag, methods, abcError, revision, error;
        try {
            const group = await Promise.allSettled([
                collect(input, parts),
                readSource('tools/audit-swf-tags.js', helperHash, 200),
                readSource('tools/audit-avm2-abc.js', 'a20f24d31c82adbdddc16d1ae32e0330978ff4aeb26ed0ab8d6fffc38a50ed33', 600),
                tools.ops_inspect_local_file({path: output, limit: 30}),
            ]);
            removed = await cleanup(input, parts);
            if (removed.some(x => !x.removed)) fail('temporary staging cleanup requires reconciliation');
            for (const i of [0, 1, 3]) if (group[i].status === 'rejected') throw group[i].reason;
            const abc = group[2].status === 'fulfilled' ? new Function(group[2].value)() : undefined;
            if (!abc) abcError = group[2].reason?.message;
            const parser = attach(input, group[0].value, group[1].value, abc);
            const old = expect(group[3].value, 'read existing large tag shard');
            if (!old.complete || old.items?.some((x, i) => x.line !== i + 1 || x.truncatedInLine) || !shaPattern.test(old.revision)) fail('prior tag shard read incomplete');
            const header = parser.fields.join('\t');
            const lines = old.items.map(x => x.text);
            const content = lines.join('\n') + '\n';
            if (sha256(content) !== old.revision || lines[0] !== header) fail('prior tag shard hash or schema mismatch');
            if (lines.some(x => x.split('\t', 1)[0] === input.path)) fail('source already in large shard');
            tag = await parser.tag();
            if (tag.sha !== input.sha) fail('parser output SHA differs from verified input');
            const next = content + parser.row(tag) + '\n';
            const write = expect(await tools.ops_write_file({path: output, content: next, expectedRevision: old.revision}), 'save large tag shard');
            if (write.revision !== sha256(next) || write.lineCount !== lines.length + 1) fail('written large shard disagrees with local results');
            revision = write.revision;
            if ((tag.as3 || tag.embeddedScripts) && parser.methods) {
                try { const { refs, ...counts } = await parser.methods(); methods = counts; }
                catch (e) { abcError = e.message; }
            }
        } catch (e) { error = e.message; }
        return { tag, methods, removed, revision, error, abcError };
    }
    return { pageBytes, stageBytes, stagePages, stage, collect, cleanup, attach, summarize };
})();
