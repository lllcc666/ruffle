// Read-only SWF structure analysis. The caller supplies OPS and in-memory zlib.
// This source is not a game launcher, player, test fixture, or release input.
return (() => {
    const revisionPattern = /^[0-9a-f]{64}$/;
    const maxBody = 128 * 1024 * 1024;
    const readUint16 = (b, i) => b.readUInt16LE(i);
    const readUint32 = (b, i) => b.readUInt32LE(i);
    const clean = (s) => String(s).replace(/[\x00-\x1f\x7f]/g, ' ');

    function tagReport(bytes, depth = 0) {
        if (bytes.length < 8) throw Error('truncated header');
        const signature = bytes.toString('ascii', 0, 3);
        const declared = readUint32(bytes, 4);
        if (declared <= 8 || declared - 8 > maxBody) throw Error('declared body outside analysis budget');
        if (depth > 8) throw Error('embedded SWF recursion limit');
        if (signature === 'ZWS') return { version: bytes[3], signature, declared, classification: 'lzma-unparsed' };
        let body;
        if (signature === 'CWS') {
            body = inflateSync(bytes.subarray(8), { maxOutputLength: maxBody });
        } else if (signature === 'FWS') {
            body = bytes.subarray(8);
        } else {
            throw Error('unsupported SWF signature');
        }
        if (body.length !== declared - 8) throw Error('decoded length differs from header');
        if (body.length < 5) throw Error('no RECT/frame header');
        const firstTag = Math.ceil((5 + 4 * (body[0] >>> 3)) / 8) + 4;
        const result = {
            version: bytes[3], signature, declared, tags: 0, as3: 0, abcBytes: 0, avm1: 0, actionContainers: 0,
            sprites: 0, binary: 0, embedded: 0, embeddedScripts: 0, embeddedUnknown: 0, imports: 0,
            importUrls: new Set(), symbolClasses: 0, rootClass: '', as3Flag: false, warnings: new Set(),
        };
        const stack = [[firstTag, body.length, 0]];
        const cString = (start, end) => {
            const stop = body.indexOf(0, start);
            if (stop < start || stop >= end) throw Error('unterminated tag string');
            // Legacy tags may contain non-UTF-8; counts remain authoritative.
            return [body.toString('utf8', start, stop), stop + 1];
        };
        while (stack.length) {
            let [pos, end, nesting] = stack.pop();
            let seenEnd = false;
            if (nesting > 64) throw Error('sprite nesting analysis limit');
            while (pos < end) {
                if (pos + 2 > end) throw Error('truncated tag code');
                const h = readUint16(body, pos);
                pos += 2;
                const code = h >>> 6;
                let size = h & 63;
                if (size === 63) {
                    if (pos + 4 > end) throw Error('truncated extended tag size');
                    size = readUint32(body, pos);
                    pos += 4;
                }
                const start = pos;
                const stop = start + size;
                if (stop > end) throw Error('tag crosses container boundary');
                pos = stop;
                result.tags++;
                if (code === 0) {
                    seenEnd = true;
                    if (size !== 0 || (stop !== end && body.subarray(stop, end).some(x => x !== 0))) {
                        result.warnings.add('nonpadding-data-after-End');
                    }
                    break;
                }
                if (code === 39) { // DefineSprite owns its own control tag stream.
                    if (size < 4) throw Error('truncated DefineSprite header');
                    stack.push([start + 4, stop, nesting + 1]);
                    result.sprites++;
                } else if (code === 72 || code === 82) {
                    if (code === 82 && size < 5) throw Error('truncated DoABC2 header');
                    const abc = code === 72 ? start : cString(start + 4, stop)[1];
                    if (abc + 4 > stop) throw Error('truncated ABC header');
                    result.as3++;
                    result.abcBytes += stop - abc;
                } else if ((code === 12 && size > 1) || (code === 59 && size > 3)) {
                    result.avm1++;
                } else if (code === 7 || code === 34) {
                    // Buttons can embed actions; exclude these from resources-only until resolved.
                    result.actionContainers++;
                } else if ((code === 26 || code === 70 || code === 94) && size && (body[start] & 128)) {
                    result.actionContainers++; // HasClipActions.
                } else if (code === 69 && size >= 4) {
                    result.as3Flag ||= (body[start] & 8) !== 0;
                } else if (code === 76) {
                    if (size < 2) throw Error('truncated SymbolClass');
                    const count = readUint16(body, start);
                    let ofs = start + 2;
                    for (let n = 0; n < count; n++) {
                        if (ofs + 2 > stop) throw Error('truncated SymbolClass entry');
                        const id = readUint16(body, ofs);
                        const [name, next] = cString(ofs + 2, stop);
                        ofs = next;
                        if (id === 0 && nesting === 0) result.rootClass = clean(name).slice(0, 240);
                        result.symbolClasses++;
                    }
                } else if (code === 57 || code === 71) {
                    result.imports++;
                    // Do not export URLs, credentials, or query strings in the inventory.
                    const [url] = cString(start, stop);
                    result.importUrls.add(/^[a-z][a-z\d+.\-]*:/i.test(url) ? 'absolute' : 'relative');
                } else if (code === 87) {
                    if (size < 6) throw Error('truncated DefineBinaryData');
                    result.binary++;
                    const payload = body.subarray(start + 6, stop);
                    if (payload.length < 8 || !/^[FCZ]WS$/.test(payload.toString('ascii', 0, 3))) continue;
                    result.embedded++;
                    try {
                        const nested = tagReport(payload, depth + 1);
                        const kind = nested.classification;
                        if (kind === 'lzma-unparsed' || kind === 'unresolved-action-containers' || nested.embeddedUnknown) {
                            result.embeddedUnknown++;
                        }
                        if (nested.as3 || nested.avm1 || nested.embeddedScripts) result.embeddedScripts++;
                    } catch {
                        result.embeddedUnknown++;
                    }
                }
            }
            if (!seenEnd) throw Error('missing End tag');
        }
        // BinaryData without a recognizable SWF header is counted, not presumed inert.
        result.classification = result.as3 ? (result.avm1 ? 'avm2-and-avm1-tags' : 'avm2-tags')
            : result.avm1 ? 'avm1-tags'
            : result.embeddedScripts ? 'embedded-scripts'
            : result.actionContainers || result.embeddedUnknown ? 'unresolved-action-containers'
            : result.binary > result.embedded ? 'no-script-tags-opaque-binary'
            : result.imports ? 'no-script-tags-imports'
            : result.warnings.size ? 'no-script-tags-with-warnings'
            : 'no-script-tags';
        result.importUrls = [...result.importUrls].sort().join(',');
        result.warnings = [...result.warnings].sort().join(',');
        return result;
    }

    async function readOne(path, knownBytes) {
        let offset = 1, total = 0, sha = '';
        const chunks = [];
        try {
            while (total < knownBytes) {
                const result = await tools.ops_inspect_local_file({ path, view: 'hex', offset, limit: 1900 });
                if (result.status !== 'completed' && result.status !== 'partial') {
                    throw Error('OPS ' + (result.error?.code || result.status));
                }
                const data = result.data;
                if (data.bytes !== knownBytes || !revisionPattern.test(data.revision)) throw Error('inventory size or revision mismatch');
                if (sha && sha !== data.revision) throw Error('input changed between pages');
                sha = data.revision;
                const before = total;
                for (const item of data.items || []) {
                    if (item.view !== 'hex' || item.offset !== total || typeof item.text !== 'string') throw Error('noncontiguous hex page');
                    const text = item.text.replace(/\s/g, '');
                    if (!/^(?:[0-9a-f]{2})+$/i.test(text)) throw Error('invalid hex page');
                    const chunk = Buffer.from(text, 'hex');
                    chunks.push(chunk);
                    total += chunk.length;
                }
                if (total <= before || total > knownBytes) throw Error('incomplete or oversized OPS page');
                if (total < knownBytes) {
                    if (!Number.isInteger(data.nextOffset) || 16 * (data.nextOffset - 1) !== total) throw Error('invalid OPS continuation');
                    offset = data.nextOffset;
                }
            }
            if (total !== knownBytes) throw Error('file state disagrees with inventory');
            const bytes = Buffer.concat(chunks, total);
            if (createHash('sha256').update(bytes).digest('hex') !== sha) throw Error('binary hash disagrees with OPS revision');
            return { path, sha, ...tagReport(bytes) };
        } catch (error) {
            return { path, sha, classification: 'unparsed', warnings: clean(error.message).slice(0, 160) };
        }
    }

    const fields = ['path', 'sha', 'signature', 'version', 'declared', 'classification', 'tags', 'as3', 'abcBytes', 'avm1',
        'actionContainers', 'sprites', 'binary', 'embedded', 'embeddedScripts', 'embeddedUnknown', 'imports', 'importUrls',
        'symbolClasses', 'rootClass', 'as3Flag', 'warnings'];
    const row = (result) => fields.map((f) => clean(result[f] ?? '')).join('\t');
    return { fields, row, readOne };
})();
