// In-memory, read-only AVM2 ABC inventory. Never instantiates a SWF or executes guest bytecode.
// Opcode names and widths are from ruffle-rs/ruffle cd4cb8f45f144d5a9209f496ee09b60ad136b5b3
// swf/src/avm2/opcode.rs and swf/src/avm2/read.rs; classic ABC 46.16 only.
return (() => {
    const opTable = new Map([
        [0x01, ["Bkpt", ""]],
        [0x02, ["Nop", ""]],
        [0x03, ["Throw", ""]],
        [0x04, ["GetSuper", "v"]],
        [0x05, ["SetSuper", "v"]],
        [0x06, ["Dxns", "v"]],
        [0x07, ["DxnsLate", ""]],
        [0x08, ["Kill", "v"]],
        [0x09, ["Label", ""]],
        [0x0c, ["IfNlt", "r"]],
        [0x0d, ["IfNle", "r"]],
        [0x0e, ["IfNgt", "r"]],
        [0x0f, ["IfNge", "r"]],
        [0x10, ["Jump", "r"]],
        [0x11, ["IfTrue", "r"]],
        [0x12, ["IfFalse", "r"]],
        [0x13, ["IfEq", "r"]],
        [0x14, ["IfNe", "r"]],
        [0x15, ["IfLt", "r"]],
        [0x16, ["IfLe", "r"]],
        [0x17, ["IfGt", "r"]],
        [0x18, ["IfGe", "r"]],
        [0x19, ["IfStrictEq", "r"]],
        [0x1a, ["IfStrictNe", "r"]],
        [0x1b, ["LookupSwitch", "rvcases"]],
        [0x1c, ["PushWith", ""]],
        [0x1d, ["PopScope", ""]],
        [0x1e, ["NextName", ""]],
        [0x1f, ["HasNext", ""]],
        [0x20, ["PushNull", ""]],
        [0x21, ["PushUndefined", ""]],
        [0x23, ["NextValue", ""]],
        [0x24, ["PushByte", "b"]],
        [0x25, ["PushShort", "v"]],
        [0x26, ["PushTrue", ""]],
        [0x27, ["PushFalse", ""]],
        [0x28, ["PushNaN", ""]],
        [0x29, ["Pop", ""]],
        [0x2a, ["Dup", ""]],
        [0x2b, ["Swap", ""]],
        [0x2c, ["PushString", "v"]],
        [0x2d, ["PushInt", "v"]],
        [0x2e, ["PushUint", "v"]],
        [0x2f, ["PushDouble", "v"]],
        [0x30, ["PushScope", ""]],
        [0x31, ["PushNamespace", "v"]],
        [0x32, ["HasNext2", "vv"]],
        [0x35, ["Li8", ""]],
        [0x36, ["Li16", ""]],
        [0x37, ["Li32", ""]],
        [0x38, ["Lf32", ""]],
        [0x39, ["Lf64", ""]],
        [0x3a, ["Si8", ""]],
        [0x3b, ["Si16", ""]],
        [0x3c, ["Si32", ""]],
        [0x3d, ["Sf32", ""]],
        [0x3e, ["Sf64", ""]],
        [0x40, ["NewFunction", "v"]],
        [0x41, ["Call", "v"]],
        [0x42, ["Construct", "v"]],
        [0x43, ["CallMethod", "vv"]],
        [0x44, ["CallStatic", "vv"]],
        [0x45, ["CallSuper", "vv"]],
        [0x46, ["CallProperty", "vv"]],
        [0x47, ["ReturnVoid", ""]],
        [0x48, ["ReturnValue", ""]],
        [0x49, ["ConstructSuper", "v"]],
        [0x4a, ["ConstructProp", "vv"]],
        [0x4c, ["CallPropLex", "vv"]],
        [0x4e, ["CallSuperVoid", "vv"]],
        [0x4f, ["CallPropVoid", "vv"]],
        [0x50, ["Sxi1", ""]],
        [0x51, ["Sxi8", ""]],
        [0x52, ["Sxi16", ""]],
        [0x53, ["ApplyType", "v"]],
        [0x55, ["NewObject", "v"]],
        [0x56, ["NewArray", "v"]],
        [0x57, ["NewActivation", ""]],
        [0x58, ["NewClass", "v"]],
        [0x59, ["GetDescendants", "v"]],
        [0x5a, ["NewCatch", "v"]],
        [0x5d, ["FindPropStrict", "v"]],
        [0x5e, ["FindProperty", "v"]],
        [0x5f, ["FindDef", "v"]],
        [0x60, ["GetLex", "v"]],
        [0x61, ["SetProperty", "v"]],
        [0x62, ["GetLocal", "v"]],
        [0x63, ["SetLocal", "v"]],
        [0x64, ["GetGlobalScope", ""]],
        [0x65, ["GetScopeObject", "b"]],
        [0x66, ["GetProperty", "v"]],
        [0x67, ["GetOuterScope", "v"]],
        [0x68, ["InitProperty", "v"]],
        [0x6a, ["DeleteProperty", "v"]],
        [0x6c, ["GetSlot", "v"]],
        [0x6d, ["SetSlot", "v"]],
        [0x6e, ["GetGlobalSlot", "v"]],
        [0x6f, ["SetGlobalSlot", "v"]],
        [0x70, ["ConvertS", ""]],
        [0x71, ["EscXElem", ""]],
        [0x72, ["EscXAttr", ""]],
        [0x73, ["ConvertI", ""]],
        [0x74, ["ConvertU", ""]],
        [0x75, ["ConvertD", ""]],
        [0x76, ["ConvertB", ""]],
        [0x77, ["ConvertO", ""]],
        [0x78, ["CheckFilter", ""]],
        [0x80, ["Coerce", "v"]],
        [0x81, ["CoerceB", ""]],
        [0x82, ["CoerceA", ""]],
        [0x83, ["CoerceI", ""]],
        [0x84, ["CoerceD", ""]],
        [0x85, ["CoerceS", ""]],
        [0x86, ["AsType", "v"]],
        [0x87, ["AsTypeLate", ""]],
        [0x88, ["CoerceU", ""]],
        [0x89, ["CoerceO", ""]],
        [0x90, ["Negate", ""]],
        [0x91, ["Increment", ""]],
        [0x92, ["IncLocal", "v"]],
        [0x93, ["Decrement", ""]],
        [0x94, ["DecLocal", "v"]],
        [0x95, ["TypeOf", ""]],
        [0x96, ["Not", ""]],
        [0x97, ["BitNot", ""]],
        [0xa0, ["Add", ""]],
        [0xa1, ["Subtract", ""]],
        [0xa2, ["Multiply", ""]],
        [0xa3, ["Divide", ""]],
        [0xa4, ["Modulo", ""]],
        [0xa5, ["LShift", ""]],
        [0xa6, ["RShift", ""]],
        [0xa7, ["URShift", ""]],
        [0xa8, ["BitAnd", ""]],
        [0xa9, ["BitOr", ""]],
        [0xaa, ["BitXor", ""]],
        [0xab, ["Equals", ""]],
        [0xac, ["StrictEquals", ""]],
        [0xad, ["LessThan", ""]],
        [0xae, ["LessEquals", ""]],
        [0xaf, ["GreaterThan", ""]],
        [0xb0, ["GreaterEquals", ""]],
        [0xb1, ["InstanceOf", ""]],
        [0xb2, ["IsType", "v"]],
        [0xb3, ["IsTypeLate", ""]],
        [0xb4, ["In", ""]],
        [0xc0, ["IncrementI", ""]],
        [0xc1, ["DecrementI", ""]],
        [0xc2, ["IncLocalI", "v"]],
        [0xc3, ["DecLocalI", "v"]],
        [0xc4, ["NegateI", ""]],
        [0xc5, ["AddI", ""]],
        [0xc6, ["SubtractI", ""]],
        [0xc7, ["MultiplyI", ""]],
        [0xd0, ["GetLocal0", ""]],
        [0xd1, ["GetLocal1", ""]],
        [0xd2, ["GetLocal2", ""]],
        [0xd3, ["GetLocal3", ""]],
        [0xd4, ["SetLocal0", ""]],
        [0xd5, ["SetLocal1", ""]],
        [0xd6, ["SetLocal2", ""]],
        [0xd7, ["SetLocal3", ""]],
        [0xef, ["Debug", "bvbv"]],
        [0xf0, ["DebugLine", "v"]],
        [0xf1, ["DebugFile", "v"]],
        [0xf2, ["BkptLine", "v"]],
        [0xf3, ["Timestamp", ""]],
    ]);

    const qualified = /^flash(?:\.[A-Za-z_$][\w$]*)+$/;
    const identifier = /^[A-Za-z_$][\w$]{0,95}$/;
    const swfReaderHash = 'fe85b5d35c0b1d338e411b5c9f7683d3cb733bf85e3f74251ffecf7505c71298';
    const nameOps = new Set(('AsType CallProperty CallPropLex CallPropVoid CallSuper CallSuperVoid Coerce ConstructProp DeleteProperty FindDef FindProperty FindPropStrict GetDescendants GetLex GetProperty GetSuper InitProperty IsType SetProperty SetSuper').split(' '));
    const scopeOps = new Set(['FindDef', 'FindProperty', 'FindPropStrict', 'GetLex']);
    const typeOps = new Set(['AsType', 'Coerce', 'IsType']);
    const watched = new Set(('addEventListener allowCodeImport allowDomain allowInsecureDomain bytesLoaded bytesTotal checkPolicyFile close colorCorrection computeSpectrum copyPixels currentLabels decode draw drawWithQuality embedFonts getDefinition getDefinitionByName getPixel getPixel32 getPixels getVector gotoAndPlay gotoAndStop load loadBytes loadPolicyFile lock play readMultiByte removeEventListener setPixel setPixel32 setPixels setVector soundTransform stop unload unloadAndStop unlock updateAfterEvent useHandCursor weakKeys').split(' '));
    const defaultKinds = new Set([0, 1, 3, 4, 5, 6, 8, 10, 11, 12, 0x16, 0x17, 0x18, 0x19, 0x1a]);
    const namespaceKinds = new Set([5, 8, 0x16, 0x17, 0x18, 0x19, 0x1a]);
    const builtin = new Set(['Array', 'Boolean', 'Class', 'Date', 'Error', 'Function', 'int', 'Math', 'Namespace', 'Number', 'Object', 'QName', 'RegExp', 'String', 'uint', 'Vector', 'XML', 'XMLList']);
    const fail = (why) => { throw Error(why); };
    const printable = (s) => String(s).replace(/[\x00-\x1f\x7f]/g, ' ');

    class Reader {
        constructor(data) { this.data = data; this.pos = 0; }
        take(size) {
            if (!Number.isSafeInteger(size) || size < 0 || size > this.data.length - this.pos) fail('truncated table or operand');
            const start = this.pos;
            this.pos += size;
            return this.data.subarray(start, this.pos);
        }
        byte() { return this.take(1)[0]; }
        u16() { return this.take(2).readUInt16LE(); }
        s24() { return this.take(3).readIntLE(0, 3); }
        encoded(max = 0x3fffffff) {
            let value = 0;
            for (let n = 0; n < 5; n++) {
                const byte = this.byte();
                value += (byte & 127) * 2 ** (7 * n);
                if (!(byte & 128)) {
                    if (value > max) fail('encoded integer out of range');
                    return value;
                }
            }
            return fail('unterminated encoded integer');
        }
        amount(minBytes) {
            const n = this.encoded();
            if (n > 2_000_000 || n * minBytes > this.data.length - this.pos) fail('table count outside buffer or analysis budget');
            return n;
        }
        index(count, allowZero = true) {
            const n = this.encoded();
            if (n >= count || (!allowZero && n === 0)) fail('constant or declaration index out of range');
            return n;
        }
        pool(minBytes, element) {
            const n = Math.max(0, this.encoded() - 1);
            if (n > 2_000_000 || n * minBytes > this.data.length - this.pos) fail('constant pool outside buffer or analysis budget');
            const items = [null];
            for (let i = 0; i < n; i++) items.push(element());
            return items;
        }
        list(minBytes, element) {
            const n = this.amount(minBytes);
            const items = [];
            for (let i = 0; i < n; i++) items.push(element());
            return items;
        }
    }

    function decodeBody(bytes, exceptions, pool, counts) {
        const r = new Reader(bytes);
        if (bytes.length > 2_000_000) fail('body exceeds disassembly budget');
        const ins = [], byPc = new Map();
        let localCalls = 0, closures = 0;
        while (r.pos < bytes.length) {
            const pc = r.pos, op = r.byte(), d = opTable.get(op);
            if (!d) fail('opcode not in pinned reader: 0x' + op.toString(16) + ' at PC ' + pc);
            const [mnemonic, shape] = d;
            let branch = [], operands = [];
            if (op === 0x1b) {
                branch.push(pc + r.s24());
                const count = r.encoded() + 1;
                if (count > 200_000 || count * 3 > bytes.length - r.pos) fail('lookupswitch table outside body or analysis budget');
                for (let i = 0; i < count; i++) branch.push(pc + r.s24());
            } else if (shape === 'r') {
                const offset = r.s24();
                branch.push(r.pos + offset);
            } else {
                // The pinned reader converts an encoded 32-bit PushShort operand to i16.
                for (const k of shape) {
                    operands.push(k === 'v' ? r.encoded(op === 0x25 ? 0xffffffff : 0x3fffffff) : k === 'b' ? r.byte() : r.u16());
                }
            }
            if (op === 0x44 || op === 0x40) {
                if (operands[0] >= counts.methods) fail('method operand outside method table');
                if (op === 0x44) localCalls++; else closures++;
            }
            if (op === 0x58 && operands[0] >= counts.classes) fail('newclass operand outside class table');
            if (op === 0x5a && operands[0] >= exceptions.length) fail('newcatch operand outside exception table');
            if (nameOps.has(mnemonic) && operands[0] >= pool.length) fail('multiname operand outside pool');
            byPc.set(pc, ins.length);
            ins.push({ pc, op, mnemonic, next: r.pos, branch, name: nameOps.has(mnemonic) ? operands[0] : null });
        }
        const reachable = new Set();
        let cfgError = '';
        try {
            if (!ins.length) fail('empty method body');
            if (ins.some(i => i.branch.some(t => !byPc.has(t)))) fail('branch target is not an instruction boundary');
            if (exceptions.some(e => e.from > e.to || e.to > bytes.length || !byPc.has(e.target))) fail('exception range or target outside body');
            if (ins.length * exceptions.length > 6_000_000) fail('exception graph outside analysis budget');
            const tentativeHandlers = new Set();
            const todo = [];
            const enqueue = (pc, exceptional = false) => {
                if (!byPc.has(pc)) fail('control flow falls off method body');
                const seen = exceptional ? tentativeHandlers : reachable;
                if (!seen.has(pc)) { seen.add(pc); todo.push([pc, exceptional]); }
            };
            enqueue(0);
            for (let j = 0; j < todo.length; j++) {
                const [pc, exceptional] = todo[j];
                const i = ins[byPc.get(pc)];
                for (const target of i.branch) enqueue(target, exceptional);
                if (![0x03, 0x10, 0x1b, 0x47, 0x48].includes(i.op)) enqueue(i.next, exceptional);
                // Over-approximate throwing instructions. Preserve a distinct handler-only label.
                for (const e of exceptions) if (e.from <= pc && pc < e.to) enqueue(e.target, true);
            }
            return { ins, reachable, tentativeHandlers, cfgError, localCalls, closures };
        } catch (e) {
            cfgError = e.message;
            return { ins, reachable: new Set(), tentativeHandlers: new Set(), cfgError, localCalls, closures };
        }
    }

    function scanAbc(bytes, record) {
        const r = new Reader(bytes);
        let stage = 'header', version = '';
        const totals = { version, classes: 0, scripts: 0, methods: 0, bodies: 0, noBody: 0, nativeNoBody: 0,
            decoded: 0, cfg: 0, instructions: 0, entryInstructions: 0, handlerInstructions: 0, branchesUnknownBodies: 0,
            namedOps: 0, unresolvedNamedOps: 0, localCalls: 0, closures: 0, structurallyComplete: false, warnings: [] };
        let statWarnings = 0;
        const warn = (message) => { if (statWarnings++ < 10) totals.warnings.push(message); };
        try {
            const minor = r.u16(), major = r.u16();
            version = totals.version = major + '.' + minor;
            if (major !== 46 || minor !== 16) fail('unsupported ABC layout ' + version);
            stage = 'pool';
            const ints = r.pool(1, () => r.encoded(0xffffffff)).length;
            const uints = r.pool(1, () => r.encoded(0xffffffff)).length;
            const doubles = r.pool(8, () => { r.take(8); return 0; }).length;
            const strings = r.pool(1, () => r.take(r.encoded()));
            const str = (i) => strings[i] && strings[i].length <= 128 ? strings[i].toString('utf8') : '';
            const namespaces = r.pool(2, () => {
                const kind = r.byte(), name = r.index(strings.length);
                if (!namespaceKinds.has(kind)) fail('unknown namespace kind');
                return { kind, name: str(name) };
            });
            const sets = r.pool(1, () => r.list(1, () => r.index(namespaces.length, false)));
            const names = r.pool(1, () => {
                const kind = r.byte();
                switch (kind) {
                    case 7: case 13: return { kind, ns: r.index(namespaces.length), name: str(r.index(strings.length)) };
                    case 15: case 16: return { kind, name: str(r.index(strings.length)) };
                    case 17: case 18: return { kind };
                    case 9: case 14: return { kind, name: str(r.index(strings.length)), nsSet: r.index(sets.length) };
                    case 27: case 28: return { kind, nsSet: r.index(sets.length) };
                    case 29: return { kind, base: r.encoded(), params: r.list(1, () => r.encoded()) };
                    default: return fail('unsupported multiname kind');
                }
            });
            for (const n of names) if (n?.kind === 29 && [n.base, ...n.params].some(i => i >= names.length)) fail('generic multiname reference out of range');
            const decl = new Set(), local = new Set();
            const splitName = (idx) => {
                const n = names[idx];
                return n && identifier.test(n.name ?? '') ? n : null;
            };
            function exactName(idx) {
                const n = splitName(idx), ns = n?.kind === 7 ? namespaces[n.ns] : null;
                return ns?.kind === 0x16 && ns.name ? ns.name + '.' + n.name : null;
            }
            function recordName(idx, kind, site) {
                const n = splitName(idx);
                if (!n) return false;
                const namespacesForName = n.kind === 7 ? [n.ns] : n.kind === 9 ? sets[n.nsSet] : null;
                for (const nsIndex of namespacesForName ?? []) {
                    const ns = namespaces[nsIndex];
                    if (ns?.kind !== 0x16) continue;
                    if (!qualified.test(ns.name) && !(ns.name === '' && builtin.has(n.name))) continue;
                    const qname = ns.name ? ns.name + '.' + n.name : n.name;
                    if (!local.has(qname)) record(qname, kind, n.kind === 7 ? 'qname' : 'ns-set-candidate', site);
                }
                if (site.pc >= 0 && watched.has(n.name) && kind !== 'type') record(n.name, kind, 'member-receiver-unresolved', site);
                return true;
            }
            function defaultValue(index, kind) {
                if (!defaultKinds.has(kind)) fail('unknown default-value kind');
                const poolSize = kind === 1 ? strings.length : kind === 3 ? ints : kind === 4 ? uints : kind === 6 ? doubles : namespaceKinds.has(kind) ? namespaces.length : null;
                if (poolSize !== null && index >= poolSize) fail('default-value index outside pool');
            }
            const multiname = () => r.index(names.length);
            const declaredType = () => { const i = multiname(); if (i) decl.add(i); return i; };
            stage = 'methods';
            const methods = r.list(4, () => {
                const argc = r.amount(1);
                declaredType();
                for (let j = 0; j < argc; j++) declaredType();
                r.index(strings.length);
                const flags = r.byte();
                if (flags & 8) {
                    const n = r.amount(2);
                    if (n > argc) fail('too many optional parameters');
                    for (let j = 0; j < n; j++) defaultValue(r.encoded(), r.byte());
                }
                if (flags & 128) for (let j = 0; j < argc; j++) r.index(strings.length);
                return { flags, owner: '' };
            });
            totals.methods = methods.length;
            const bind = (i, alias) => { if (alias && !methods[i].owner) methods[i].owner = alias; };
            const method = () => r.index(methods.length);
            stage = 'metadata';
            const metadata = r.amount(2);
            for (let i = 0; i < metadata; i++) {
                r.index(strings.length);
                const n = r.amount(2);
                for (let j = 0; j < 2 * n; j++) r.index(strings.length);
            }
            stage = 'traits/classes/scripts';
            const classCount = totals.classes = r.amount(6);
            const localNames = [];
            const safeLocal = (i) => splitName(i)?.name || '';
            function traits(owner, global = false) {
                const amount = r.amount(3);
                for (let i = 0; i < amount; i++) {
                    const n = multiname(), tag = r.byte(), kind = tag & 15;
                    r.encoded(); // slot_id or disp_id
                    if (global && exactName(n)) local.add(exactName(n));
                    if (kind === 0 || kind === 6) {
                        declaredType();
                        const value = r.encoded();
                        if (value) defaultValue(value, r.byte());
                    } else if ([1, 2, 3, 5].includes(kind)) {
                        bind(method(), (owner ? owner + ':' : '') + safeLocal(n));
                    } else if (kind === 4) {
                        r.index(classCount);
                    } else {
                        fail('unknown trait kind');
                    }
                    if (tag & 64) for (let left = r.amount(1); left; left--) r.index(metadata);
                }
            }
            for (let i = 0; i < classCount; i++) {
                const index = multiname();
                const qname = exactName(index), owner = safeLocal(index) || 'class' + i;
                if (qname) local.add(qname);
                localNames.push(owner);
                declaredType();
                const flags = r.byte();
                if (flags & 8) r.index(namespaces.length);
                for (let left = r.amount(1); left; left--) declaredType();
                bind(method(), owner + ':init');
                traits(owner);
            }
            for (const owner of localNames) {
                bind(method(), owner + ':static-init');
                traits(owner + ':static');
            }
            totals.scripts = r.amount(2);
            for (let i = 0; i < totals.scripts; i++) {
                bind(method(), 'script' + i + ':init');
                traits('script' + i, true);
            }
            stage = 'bodies';
            totals.bodies = r.amount(8);
            const seenBodies = new Set();
            for (let i = 0; i < totals.bodies; i++) {
                const index = method();
                if (seenBodies.has(index)) fail('duplicate method body');
                seenBodies.add(index);
                for (let j = 0; j < 4; j++) r.encoded();
                const code = r.take(r.encoded());
                const exceptions = r.list(5, () => {
                    const from = r.encoded(), to = r.encoded(), target = r.encoded();
                    declaredType(); multiname();
                    return { from, to, target };
                });
                traits(methods[index].owner);
                let result;
                try { result = decodeBody(code, exceptions, names, { methods: methods.length, classes: classCount }); }
                catch (e) { warn('method ' + index + ': ' + e.message); continue; }
                totals.decoded++;
                totals.instructions += result.ins.length;
                totals.entryInstructions += result.reachable.size;
                totals.handlerInstructions += [...result.tentativeHandlers].filter(pc => !result.reachable.has(pc)).length;
                totals.localCalls += result.localCalls;
                totals.closures += result.closures;
                if (result.cfgError) {
                    totals.branchesUnknownBodies++;
                    warn('method ' + index + ' CFG: ' + result.cfgError);
                } else totals.cfg++;
                for (const it of result.ins) {
                    if (it.name === null) continue;
                    totals.namedOps++;
                    const m = it.mnemonic;
                    const kind = scopeOps.has(m) ? 'lookup' : typeOps.has(m) ? 'type' : m === 'ConstructProp' ? 'construct' :
                        m.startsWith('Call') ? 'call' : /^(Set|Init|Delete)/.test(m) ? 'mutate' : 'read';
                    const reach = result.cfgError ? 'unknown' : result.reachable.has(it.pc) ? 'entry' : result.tentativeHandlers.has(it.pc) ? 'possible-handler' : 'not-reached-in-method';
                    const site = { method: index, owner: methods[index].owner, pc: it.pc, op: it.op, reach };
                    if (!recordName(it.name, kind, site)) totals.unresolvedNamedOps++;
                }
            }
            stage = 'declarations';
            for (const i of decl) recordName(i, 'declaration-type', { method: -1, owner: '', pc: -1, op: -1, reach: 'not-an-instruction' });
            totals.noBody = methods.length - seenBodies.size;
            totals.nativeNoBody = methods.filter((m, i) => (m.flags & 32) && !seenBodies.has(i)).length;
            if (r.pos !== bytes.length) fail('data follows ABC method table');
            totals.structurallyComplete = true;
        } catch (e) {
            warn(stage + ': ' + e.message + ' at ABC byte ' + r.pos);
        }
        totals.warningCount = statWarnings;
        return totals;
    }

    function attach(reader, tools, inflateSync, createHash) {
        if (createHash('sha256').update(reader).digest('hex') !== swfReaderHash) fail('SWF reader differs from audited revision');
        function one(s, before, after) {
            const at = s.indexOf(before);
            if (at < 0 || s.indexOf(before, at + before.length) !== -1) fail('SWF reader anchor mismatch');
            return s.slice(0, at) + after + s.slice(at + before.length);
        }
        let source = one(reader, 'function tagReport(bytes, depth = 0)', "function tagReport(bytes, depth = 0, inspect, container = 'root')");
        source = one(source, 'result.abcBytes += stop - abc;', 'result.abcBytes += stop - abc;\n                    inspect?.(body.subarray(abc, stop), { container, offset: abc, code });');
        source = one(source, 'const nested = tagReport(payload, depth + 1);', "const nested = tagReport(payload, depth + 1, inspect, container + '/' + start);");
        source = one(source, 'async function readOne(path, knownBytes)', 'async function readOne(path, knownBytes, inspect)');
        source = one(source, '...tagReport(bytes) };', '...tagReport(bytes, 0, inspect) };');
        return new Function('tools', 'inflateSync', 'createHash', source)(tools, inflateSync, createHash);
    }

    const fields = ['path', 'sha', 'classification', 'abc', 'embeddedAbc', 'structureComplete', 'abcBytes', 'versions', 'classes', 'scripts', 'methods', 'bodies', 'decoded', 'cfg', 'noBody', 'nativeNoBody', 'instructions', 'entryInstructions', 'handlerInstructions', 'namedOps', 'unresolvedNamedOps', 'localCalls', 'closures', 'referenceGroups', 'warningCount', 'warnings'];
    const row = (result) => fields.map(k => printable(result[k] ?? '')).join('\t');

    async function readOne(swf, path, size) {
        let abc = 0, embeddedAbc = 0, structureComplete = 0, abcBytes = 0, warningCount = 0;
        const versions = new Set(), warnings = [], refs = new Map();
        const totals = { classes: 0, scripts: 0, methods: 0, bodies: 0, decoded: 0, cfg: 0, noBody: 0, nativeNoBody: 0,
            instructions: 0, entryInstructions: 0, handlerInstructions: 0, namedOps: 0, unresolvedNamedOps: 0, localCalls: 0, closures: 0 };
        const movie = await swf.readOne(path, size, (payload, tag) => {
            const instance = ++abc;
            abcBytes += payload.length;
            if (tag.container !== 'root') embeddedAbc++;
            const a = scanAbc(payload, (name, kind, confidence, site) => {
                const key = [name, kind, confidence, site.reach].join('\t');
                const prior = refs.get(key);
                if (prior) prior.count++;
                else refs.set(key, { name, kind, confidence, ...site, ...tag, abc: instance, count: 1 });
            });
            if (a.version) versions.add(a.version);
            if (a.structurallyComplete) structureComplete++;
            for (const k of Object.keys(totals)) totals[k] += a[k];
            warningCount += a.warningCount;
            if (warnings.length < 8) warnings.push(...a.warnings.slice(0, 8 - warnings.length).map(x => 'ABC ' + instance + ': ' + x));
        });
        if (movie.warnings) { warningCount++; if (warnings.length < 8) warnings.push(movie.warnings); }
        return { path, sha: movie.sha, classification: movie.classification, abc, embeddedAbc, structureComplete, abcBytes,
            versions: [...versions].sort().join(','), ...totals, referenceGroups: refs.size, warningCount, warnings: warnings.join(' | '), refs: [...refs.values()] };
    }

    return { attach, readOne, fields, row };
})();
