// Read-only OPS audit for deployed assets wrapped in MHFXCP; never launches an AS3 loader.
// Evidence: NewDLL.swf SHA-256 b7f72c31fd2428b941803ef77e4976f4c0ea097ab865a3cb4872221c32558a99.
// NewDLL/scripts/com/taomee/plugins/bitmapController/net/skeletonLaoder/:
//   SkeletonPackage.as:16-57: exact deployed 8-byte magic, BE readShort count, u8 subtype, BE readUnsignedInt length.
//   SkeletonSubType.as:5-8,20-22: 163 subtype IDs, including key.swf byte streams.
//   SkeletonPackageLoaderManager.as:44-63,81-90,154-169: .swf-named resources downloaded as Data, passed through as ByteArray.
//   SkeletonLoader.as:448-462,607-626,654-665: key ByteArray.readObject(), then per-direction bitmap-package bytes.
// NewDLL/scripts/com/taomee/plugins/bitmapController/net/bitmapDataPackageLoader/:
//   BitmapDataPackageLoader.as:178-207,437-444,512-529: resource groups enter the bitmap parser via ByteArray.uncompress().
// Usage: evaluate only the fully read, SHA-256-pinned source with new Function('tools','createHash',source).
// Pass path, byte count and previously verified input SHA-256 to readOne. Only summaries are returned.
return (() => {
    const magic = Buffer.from([0x4d, 0x48, 0x46, 0x58, 0x43, 0x50, 0x00, 0x00]);
    const maxFile = 2 * 1024 * 1024;
    const pageRows = 1900;
    const hexSha = /^[a-f0-9]{64}$/;
    const keyIds = new Set([2,8,11,19,27,35,43,49,52,60,63,71,79,91,100,108,116,122,125,133,141,149,157]);
    const hash = (bytes) => createHash('sha256').update(bytes).digest('hex');
    const emptySha = hash(Buffer.alloc(0));
    const clean = (x) => String(x).replace(/[\x00-\x1f\x7f]/g, ' ');
    const own = (o,k) => Object.hasOwn(o,k);

    function zlibMarker(bytes) {
        if (bytes.length < 8) return '';
        const cmf = bytes[0], flg = bytes[1];
        if ((cmf & 15) !== 8 || (cmf >>> 4) > 7 || ((cmf << 8) | flg) % 31 !== 0) return '';
        if (flg & 32) return bytes.length >= 12 ? 'zlib-dictionary-header' : '';
        return 'zlib-header';
    }

    function gzipMarker(bytes) {
        if (bytes.length < 20 || bytes[0] !== 0x1f || bytes[1] !== 0x8b || bytes[2] !== 8 || (bytes[3] & 0xe0)) return '';
        const flags = bytes[3], dataEnd = bytes.length - 10; // Room for a deflate block and the 8-byte trailer.
        let at = 10;
        if (flags & 4) {
            if (at + 2 > dataEnd) return '';
            at += 2 + bytes.readUInt16LE(at);
        }
        for (const flag of [8, 16]) {
            if (!(flags & flag)) continue;
            const rest = bytes.subarray(at, dataEnd);
            const end = rest.indexOf(0);
            if (end < 0) return '';
            at += end + 1;
        }
        if (flags & 2) at += 2;
        return at <= dataEnd ? 'gzip-header' : '';
    }

    function swfMarker(bytes) {
        if (bytes.length < 8) return '';
        const signature = bytes.toString('latin1', 0, 3), version = bytes[3], declared = bytes.readUInt32LE(4);
        if (declared < 15 || version < 1) return '';
        if (signature === 'FWS' && declared === bytes.length) return 'swf-fws-header';
        if (signature === 'CWS' && version >= 6 && zlibMarker(bytes.subarray(8)) === 'zlib-header') return 'swf-cws-header';
        // Observe ZWS header fields only; no LZMA or SWF-tag parsing. Do not promote unknown data to SWF on magic alone.
        if (signature === 'ZWS' && version >= 13 && bytes.length >= 19 && bytes[12] < 225) {
            const compressed = bytes.readUInt32LE(8);
            if (compressed > 0 && (compressed === bytes.length - 12 || compressed === bytes.length - 17)) return 'swf-zws-header';
        }
        return '';
    }

    // AMF3 has no general magic. Accept only one complete anonymous dynamic object (no refs/externalization),
    // with unique short ASCII keys and inline ByteArray values. Other AMF shapes stay opaque, not absent.
    function amfByteArrayMap(bytes) {
        if (bytes.length < 4 || bytes[0] !== 0x0a || bytes[1] !== 0x0b || bytes[2] !== 0x01) return null;
        let at = 3, zlib = 0;
        const names = new Set();
        function u29() {
            let value = 0;
            for (let i = 0; i < 4; i++) {
                if (at >= bytes.length) return -1;
                const byte = bytes[at++];
                if (i === 3) {
                    value = (value << 8) | byte;
                    return value >= 0x200000 ? value : -1;
                }
                value = (value << 7) | (byte & 0x7f);
                if ((byte & 0x80) === 0) return i === 0 || value >= (1 << (7 * i)) ? value : -1;
            }
            return -1;
        }
        while (at < bytes.length) {
            const key = u29();
            if (key === 1) return names.size > 0 && at === bytes.length ? {values:names.size, zlib} : null;
            if (key < 3 || !(key & 1) || names.size >= 256) return null;
            const size = key >>> 1;
            if (size > 32 || size > bytes.length - at) return null;
            const name = bytes.toString('latin1', at, at + size);
            if (!/^(?:[A-Za-z][A-Za-z0-9_-]*|\*)$/.test(name) || names.has(name)) return null;
            names.add(name);
            at += size;
            if (at >= bytes.length || bytes[at++] !== 0x0c) return null;
            const value = u29();
            if (value < 1 || !(value & 1)) return null;
            const length = value >>> 1;
            if (length > bytes.length - at) return null;
            if (zlibMarker(bytes.subarray(at, at + length))) zlib++;
            at += length;
        }
        return null;
    }

    function summarize(bytes) {
        if (bytes.length === 0) return {envelope:'empty-file', notes:'empty; no envelope'};
        if (bytes.length < magic.length) return bytes.equals(magic.subarray(0,bytes.length))
            ? {envelope:'malformed-mhfxcp', notes:'truncated magic'}
            : {envelope:'unsupported-envelope', notes:'not exact MHFXCP magic; payload unknown'};
        if (!bytes.subarray(0, magic.length).equals(magic)) return {envelope:'unsupported-envelope', notes:'not exact MHFXCP magic; payload unknown'};
        if (bytes.length < 10) return {envelope:'malformed-mhfxcp', notes:'truncated signed record count'};
        const declaredRecords = bytes.readInt16BE(8);
        if (declaredRecords < 0) return {envelope:'malformed-mhfxcp', declaredRecords, notes:'negative signed record count'};
        if (declaredRecords > Math.floor((bytes.length - 10) / 5)) return {envelope:'malformed-mhfxcp', declaredRecords, notes:'minimum record headers exceed file length'};
        let cursor = 10, boundedRecords = 0, payloadBytes = 0, duplicateSubtypes = 0, unknownSubtypeRecords = 0;
        let amfByteArrays = 0, amfZlibHeaders = 0;
        const markers = Object.create(null), subtypeIds = new Set(), amfSubtypes = new Set(), amfKeySubtypes = new Set();
        const sorted = (ids) => [...ids].sort((a,b) => a - b).join(',');
        function result(envelope, notes) {
            return {envelope, declaredRecords, boundedRecords, payloadBytes, remainingBytes:bytes.length - cursor,
                payloadMarkers:Object.keys(markers).sort().map(k => k + '=' + markers[k]).join(';'),
                subtypeIds:sorted(subtypeIds), duplicateSubtypes, unknownSubtypeRecords, amf3Subtypes:sorted(amfSubtypes),
                amf3KeySubtypes:sorted(amfKeySubtypes), amfByteArrays, amfZlibHeaders, notes};
        }
        for (let i = 0; i < declaredRecords; i++) {
            if (bytes.length - cursor < 5) return result('malformed-mhfxcp', 'short header at record ' + (i + 1));
            const sub = bytes[cursor], length = bytes.readUInt32BE(cursor + 1), payloadStart = cursor + 5;
            if (length > bytes.length - payloadStart) return result('malformed-mhfxcp', 'payload crosses file boundary at record ' + (i + 1));
            // Flash ByteArray.readBytes(..., 0, 0) reads all available bytes. Do not silently use literal zero if bytes remain.
            if (length === 0 && payloadStart < bytes.length) return result('malformed-mhfxcp', 'zero length with bytes remaining; AS3 readBytes default at record ' + (i + 1));
            const payload = bytes.subarray(payloadStart, payloadStart + length);
            const amf = amfByteArrayMap(payload);
            const kind = length === 0 ? 'empty' : swfMarker(payload) || (amf ? 'amf3-bytearray-map' : '')
                || zlibMarker(payload) || gzipMarker(payload) || 'opaque';
            markers[kind] = own(markers,kind) ? markers[kind] + 1 : 1;
            if (subtypeIds.has(sub)) duplicateSubtypes++;
            if (sub >= 163) unknownSubtypeRecords++;
            subtypeIds.add(sub);
            if (kind === 'amf3-bytearray-map') {
                amfSubtypes.add(sub);
                if (keyIds.has(sub)) amfKeySubtypes.add(sub);
                amfByteArrays += amf.values;
                amfZlibHeaders += amf.zlib;
            }
            cursor = payloadStart + length;
            boundedRecords++;
            payloadBytes += length;
        }
        return cursor === bytes.length ? result('mhfxcp-complete', '')
            : result('mhfxcp-trailing-data', 'unclassified bytes after the declared records');
    }

    function pageCost(bytes) { return Number.isSafeInteger(bytes) && bytes >= 0 && bytes <= maxFile ? Math.max(1,Math.ceil(bytes / (pageRows * 16))) : 0; }
    async function readOne(path, knownBytes, expectedSha) {
        const row = {path, sha256:expectedSha, bytes:knownBytes};
        const failure = (reason) => ({...row, verification:'unverified', envelope:'not-read', notes:clean(reason).slice(0,200)});
        if (typeof path !== 'string' || typeof expectedSha !== 'string' || !hexSha.test(expectedSha)) return failure('invalid path or missing verified source SHA-256');
        if (!pageCost(knownBytes)) return failure('file size outside the full-read budget of ' + maxFile + ' bytes');
        try {
            if (knownBytes === 0) {
                const s = await tools.ops_stat({path});
                if (s.status !== 'completed') return failure('OPS stat: ' + (s.error?.code || s.status));
                if (s.data.exists !== true || s.data.bytes !== 0 || s.data.revision !== expectedSha || expectedSha !== emptySha) return failure('empty file hash or length no longer matches manifest');
                return {...row, verification:'verified', ...summarize(Buffer.alloc(0))};
            }
            const bytes = Buffer.alloc(knownBytes);
            let written = 0, offset = 1;
            while (written < knownBytes) {
                const r = await tools.ops_inspect_local_file({path, view:'hex', offset, limit:pageRows});
                if (r.status !== 'completed' && r.status !== 'partial') return failure('OPS hex read: ' + (r.error?.code || r.status));
                const d = r.data;
                if (d.bytes !== knownBytes || d.revision !== expectedSha) return failure('OPS page SHA-256 or length differs from verified manifest');
                const before = written;
                for (const item of d.items || []) {
                    if (item.view !== 'hex' || item.offset !== written || typeof item.text !== 'string') return failure('noncontiguous OPS hex response');
                    const hex = item.text.replace(/\s/g,'');
                    if (!/^(?:[0-9a-f]{2})+$/i.test(hex) || hex.length / 2 > knownBytes - written) return failure('invalid OPS hex length or content');
                    const chunk = Buffer.from(hex,'hex');
                    chunk.copy(bytes,written);
                    written += chunk.length;
                }
                if (written <= before) return failure('empty OPS hex response');
                if (written < knownBytes) {
                    if (!Number.isSafeInteger(d.nextOffset) || d.nextOffset <= offset || (d.nextOffset - 1) * 16 !== written) return failure('invalid OPS hex continuation');
                    offset = d.nextOffset;
                }
            }
            if (written !== knownBytes || hash(bytes) !== expectedSha) return failure('reconstructed bytes failed SHA-256 or length verification');
            return {...row, verification:'verified', ...summarize(bytes)};
        } catch (error) {
            return failure(error.message || 'unexpected OPS or analysis failure');
        }
    }

    async function readBatch(entries, requestedBudget = 118, requestedWorkers = 10) {
        const budget = Math.min(120, Math.max(1, Number.isInteger(requestedBudget) ? requestedBudget : 118));
        const workers = Math.min(12, Math.max(1, Number.isInteger(requestedWorkers) ? requestedWorkers : 10));
        const chosen = [];
        let cost = 0;
        for (const entry of entries) {
            const n = pageCost(entry.bytes);
            if (cost + n > budget || chosen.length >= budget) break;
            cost += n;
            chosen.push(entry);
        }
        const results = new Array(chosen.length);
        let index = 0;
        await Promise.all(Array.from({length:Math.min(workers,chosen.length)},async () => {
            while (index < chosen.length) {
                const i = index++, e = chosen[i];
                results[i] = await readOne(e.path,e.bytes,e.sha256);
            }
        }));
        return {results, cost};
    }

    // Remaining bytes count from the last fully bounded record. No payload data, AMF names, or decompression output are exported.
    // Marker counts are not a parser for general AMF, SWF tags, decompressed bitmap contents, or undiscovered embedded objects.
    const fields = ['path','sha256','bytes','verification','envelope','declaredRecords','boundedRecords','payloadBytes',
        'remainingBytes','payloadMarkers','subtypeIds','duplicateSubtypes','unknownSubtypeRecords','amf3Subtypes',
        'amf3KeySubtypes','amfByteArrays','amfZlibHeaders','notes'];
    const row = (result) => fields.map(f => clean(result[f] ?? '')).join('\t');
    // The scan is read-only. This helper checks the durable summary before reading resources and
    // prepares, but does not apply, a revision-guarded append before the two finished skeleton rows.
    async function prepareClothBatch(options) {
        const {root, checkpointPath, checkpointSha, priorPath, priorSha, clothOffset} = options;
        if (!hexSha.test(checkpointSha) || !hexSha.test(priorSha) || !Number.isSafeInteger(clothOffset) || clothOffset < 1 || clothOffset >= 724) {
            throw Error('resume requires a pinned checkpoint, prior TSV, and a cloth offset in [1,723]');
        }
        const safe = (fn) => Promise.resolve().then(fn).catch(e => ({status:'dispatch',error:{message:e.message}}));
        const ok = (outcome) => outcome.status === 'completed' || outcome.status === 'partial';
        const [read, glob] = await Promise.all([
            safe(() => tools.ops_read_files({files:[{path:checkpointPath,offset:clothOffset+1,limit:3},
                {path:priorPath,offset:clothOffset+2,limit:80}]})),
            safe(() => tools.ops_glob({path:root,pattern:['cloth/*.swf'],kind:'file',outputMode:'details',sort:'path',offset:clothOffset,limit:80})),
        ]);
        if (!ok(read) || !ok(glob)) throw Error('OPS checkpoint/manifest read: ' + (read.error?.message || glob.error?.message || 'missing result'));
        const [current,prior] = read.data.items || [], d = glob.data;
        const lineRange = (f,sha,start) => f?.status === 'completed' && !f.error && f.revision === sha && f.items?.length
            && f.items.every((r,i) => r.line === start+i && !r.truncatedInLine && typeof r.text === 'string');
        if (!lineRange(current,checkpointSha,clothOffset+1) || !current.complete || current.items.length !== 3 || current.lineCount !== clothOffset+3) {
            throw Error('invalid or stale summary checkpoint');
        }
        if (!lineRange(prior,priorSha,clothOffset+2) || prior.lineCount !== 727) throw Error('invalid or stale original SWF inventory');
        if (!d.scanComplete || d.matchedTotal !== 724 || !d.pageComplete || !d.items?.length || d.nextOffset !== clothOffset+d.items.length) {
            throw Error('invalid cloth glob continuation');
        }
        const tail = current.items.map(x => x.text), entries = [];
        let last = tail[0].split('\t')[0];
        if (!/\\cloth\\[^\\]+\.swf\t/.test(tail[0]) || !tail[1].includes('\\skeleton\\color.swf\t')
            || !tail[2].includes('\\skeleton\\nocolor.swf\t')) throw Error('checkpoint group order mismatch');
        for (const [i,entry] of d.items.slice(0,prior.items.length).entries()) {
            const [path,sha256,,,,old] = prior.items[i].text.split('\t');
            if (entry.path !== path || path <= last || old !== 'unparsed' || !hexSha.test(sha256)
                || !Number.isSafeInteger(entry.bytes) || entry.bytes < 0) throw Error('prior and current path lists disagree at offset ' + (clothOffset+i));
            entries.push({path,sha256,bytes:entry.bytes});
            last = path;
        }
        const {results,cost} = await readBatch(entries,options.budget,options.workers);
        const failure = results.findIndex((x,i) => x.verification !== 'verified' || x.path !== entries[i].path || x.sha256 !== entries[i].sha256);
        const verified = failure < 0 ? results : results.slice(0,failure);
        const nextClothOffset = clothOffset + verified.length;
        if (nextClothOffset === 724 && (d.nextOffset !== 724 || entries.length !== verified.length)) throw Error('terminal glob coverage mismatch');
        const counts = Object.create(null), markers = Object.create(null);
        for (const x of verified) {
            counts[x.envelope] = (counts[x.envelope] || 0) + 1;
            for (const m of (x.payloadMarkers || '').matchAll(/([a-z0-9-]+)=(\d+)/g)) markers[m[1]] = (markers[m[1]] || 0) + Number(m[2]);
        }
        const edit = verified.length === 0 ? null : {path:checkpointPath,expectedRevision:checkpointSha,edits:[{
            oldText:tail.join('\n')+'\n',newText:[tail[0],...verified.map(row),...tail.slice(1)].join('\n')+'\n',
        }]};
        return {edit, cost, attempted:results.length, nextClothOffset, nextPath:d.items[verified.length]?.path || null,
            counts, markers, problem:failure < 0 ? null : results[failure]};
    }

    return {readOne,readBatch,prepareClothBatch,fields,row};
})();
