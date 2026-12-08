import { crc32 } from 'node:zlib';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import { protocolMarkup } from './html.mjs';

const mapValues = (object, transform) =>
  Object.fromEntries(Object.entries(object).map(([key, value]) => [key, transform(value, key)]));

/** Project dehydrated data to the client-visible values, as extractData does. */
export function extractData(value) {
  if (Array.isArray(value) && value.length === 2 && value[1] !== null
      && typeof value[1] === 'object' && Object.hasOwn(value[1], 's')) {
    [value] = value;
  }
  if (Array.isArray(value)) return value.map(extractData);
  if (value !== null && typeof value === 'object') return mapValues(value, extractData);
  return value;
}

function normalizeRun(run, { backend, origin, s3Origin, compareLimits }) {
  const ids = new Map();
  function id(value) {
    assert.equal(typeof value, 'string', 'component id must be a string');
    assert.ok(value, 'component id must not be empty');
    if (!ids.has(value)) ids.set(value, '@component-' + (ids.size + 1));
    return ids.get(value);
  }

  const uploads = new Map();
  function upload(value, signed = true) {
    assert.equal(typeof value, 'string', 'upload reference must be text');
    let key = value;
    if (backend === 'php') {
      const match = signed
        ? /^(?:livewire-file:)?[0-9a-f]{8}:\/?([a-zA-Z0-9.-]+)$/.exec(value)
        : /^([a-zA-Z0-9.-]+)$/.exec(value);
      assert.ok(match, 'invalid PHP upload reference');
      key = match[1];
    } else {
      assert.match(value, /^[a-zA-Z0-9]{40}\.[0-9]+\.[0-9a-f]{64}$/);
    }
    if (!uploads.has(key)) uploads.set(key, '@upload-' + (uploads.size + 1));
    return uploads.get(key);
  }

  function uploadData(value) {
    if (Array.isArray(value)) {
      if (value.length === 2 && ['fil', 'ox-upload'].includes(value[1]?.s)) return upload(value[0]);
      return value.map(uploadData);
    }
    if (value !== null && typeof value === 'object') return mapValues(value, uploadData);
    return value;
  }

  function uploadUrl(value, kind) {
    const url = new URL(value);
    assert.equal(url.origin, origin);
    assert.match(url.searchParams.get('signature'), /^[0-9a-f]{64}$/);
    assert.match(url.searchParams.get('expires'), /^[0-9]+$/);
    const path = backend === 'php'
      ? (kind === 'preview' ? /\/preview-file\/[^/]+$/ : /\/upload-file$/)
      : (kind === 'preview' ? /\/preview\/[^/]+$/ : /\/upload$/);
    assert.match(url.pathname, path);
    if (kind === 'preview') upload(url.pathname.split('/').at(-1), false);
    return '<signed-' + kind + '-url>';
  }

  // Livewire uses the Blade path and a compile-time counter. Oxwire uses
  // the oxblade site key (or a digest of the explicit key). Map keys
  // consistently across snapshots and effects, preserving payload order.
  const blockKeys = { scripts: new Map(), assets: new Map() };
  function blockKey(kind, key) {
    assert.match(key, backend === 'php' ? /^\d+-\d+$/ : /^(?:key-)?[a-f0-9]{64}$/);
    const keys = blockKeys[kind];
    if (!keys.has(key)) keys.set(key, '@' + kind + '-' + (keys.size + 1));
    return keys.get(key);
  }

  function blocks(kind, value) {
    return Object.entries(value).map(([key, html]) => {
      assert.equal(typeof html, 'string', kind + ' HTML');
      return [blockKey(kind, key), html.trim()];
    });
  }

  const islandKeys = new Map();
  const islandOwners = new Map();
  const defaultIslandNames = new Map();
  function islandKey(token) {
    assert.match(token, backend === 'php' ? /^[a-f0-9]{8}-[1-9]\d*$/ : /^[a-f0-9]{64}(?:-[a-f0-9]{32})?$/);
    if (!islandKeys.has(token)) islandKeys.set(token, '@island-' + (islandKeys.size + 1));
    return islandKeys.get(token);
  }

  function islandName(name, token) {
    if (name !== token && !(backend === 'oxwire' && name === token.split('-')[0])) return name;
    if (!defaultIslandNames.has(name)) defaultIslandNames.set(name, islandKey(token));
    return defaultIslandNames.get(name);
  }

  function snapshot(value) {
    const { checksum, data, memo, ...extra } = typeof value === 'string' ? JSON.parse(value) : value;
    assert.ok(typeof checksum === 'string' && checksum.length, 'snapshot must contain a checksum');
    const { release, id: componentId, children, ...rest } = memo;
    if (backend === 'oxwire') {
      delete rest.bind;
      delete rest.kids;
      const entries = rest.islands ?? [];
      assert.equal(new Set(entries.map(entry => entry.token)).size, entries.length, 'each mounted occurrence must address a distinct DOM range');
      for (const { token } of entries) {
        if (!islandOwners.has(token)) islandOwners.set(token, componentId);
        assert.equal(islandOwners.get(token), componentId, 'island range must have one component owner');
      }
      const ids = rest.oxwireIslandBindingIds ?? [];
      assert.ok(Array.isArray(ids), 'mounted island binding IDs must be an array');
      assert.equal(ids.length, entries.length, 'each mounted occurrence must have a binding');
      for (const id of ids) assert.match(id, /^[0-9A-Za-z]{32}$/);
      assert.equal(new Set(ids).size, ids.length, 'each mounted occurrence must have its own binding');
      delete rest.oxwireIslandBindingIds;
      // Older Oxwire recordings predate descriptors. When present, check
      // their bounded opaque wire form before comparing public behavior.
      if (rest.oxwireIslandDescriptors !== undefined) {
        const descriptors = rest.oxwireIslandDescriptors;
        assert.ok(Array.isArray(descriptors));
        assert.equal(descriptors.length, entries.length, 'each mounted occurrence must have a descriptor');
        for (const encoded of descriptors) {
          assert.equal(typeof encoded, 'string');
          const bytes = Buffer.from(encoded, 'base64');
          assert.equal(bytes.toString('base64'), encoded);
          assert.ok(bytes.length <= 16 * 1024, 'island descriptor exceeds its wire cap');
          assert.equal(bytes.subarray(0, 5).toString('hex'), '4f58525301', 'island descriptor version');
        }
        delete rest.oxwireIslandDescriptors;
      }
      const parents = rest.oxwireIslandParents ?? [];
      assert.ok(Array.isArray(parents), 'mounted island parent chains must be an array');
      assert.equal(parents.length, entries.length, 'each mounted occurrence must record its parent chain');
      for (const [index, chain] of parents.entries()) {
        assert.ok(Array.isArray(chain));
        let previous = -1;
        for (const parent of chain) {
          const position = ids.indexOf(parent);
          assert.ok(position > previous && position < index, 'ancestors must precede an island in mount order');
          previous = position;
        }
      }
      delete rest.oxwireIslandParents;
      if (rest.oxwireIslandLoads !== undefined) {
        assert.ok(Array.isArray(rest.oxwireIslandLoads));
        const granted = new Set();
        for (const grant of rest.oxwireIslandLoads) {
          const raw = Buffer.from(grant, 'base64').toString('utf8');
          const macAt = raw.lastIndexOf('.');
          assert.match(raw.slice(macAt + 1), /^[0-9a-f]{64}$/);
          const { id, name, params } = JSON.parse(raw.slice(0, macAt));
          assert.equal(id, memo.id, 'island grant component instance');
          assert.equal(name, memo.name, 'island grant component name');
          assert.equal(params.kind, 'island-load');
          const index = ids.indexOf(params.id);
          assert.ok(index >= 0, 'grant must belong to a mounted occurrence');
          assert.equal(entries[index].name, params.name);
          assert.equal(entries[index].token, params.token);
          assert.ok(!granted.has(params.id), 'at most one grant per occurrence');
          granted.add(params.id);
          assert.deepEqual(params.parents, parents[index], 'grant must bind the mounted parent chain');
          assert.match(params.site, /^[0-9a-f]{64}$/);
          assert.ok(params.token.startsWith(params.site + '-'), 'grant must bind its defining site revision');
        }
        delete rest.oxwireIslandLoads;
      }
    }
    const normalizedMemo = { ...rest, id: id(componentId) };
    if (Array.isArray(normalizedMemo.parent) && normalizedMemo.parent.length === 2) {
      normalizedMemo.parent = [id(normalizedMemo.parent[0]), normalizedMemo.parent[1]];
    }
    if (Array.isArray(normalizedMemo.slots)) {
      normalizedMemo.slots = normalizedMemo.slots.map(({ marked, ...slot }) => {
        if (marked !== undefined) {
          assert.equal(backend, 'oxwire', 'unexpected opaque slot record');
          assert.equal(slot.content, undefined, 'slot must have exactly one content encoding');
          // Compare the clean body in these browser fixtures. The native
          // morph test compares emitted sites after the real signed replay.
          assert.equal(typeof marked, 'string', 'invalid marked slot encoding');
          assert.ok(marked.length <= Math.ceil((16 * 1024 * 1024) / 3) * 4);
          const bytes = Buffer.from(marked, 'base64');
          assert.equal(bytes.toString('base64'), marked, 'noncanonical marked slot encoding');
          assert.ok(bytes.length >= 62 && bytes.length <= 16 * 1024 * 1024);
          assert.equal(bytes.subarray(0, 5).toString('hex'), '4f584d4801');
          const htmlSize = bytes.readBigUInt64LE(6);
          assert.ok(htmlSize <= BigInt(bytes.length - 62), 'invalid marked slot HTML size');
          slot.content = new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(14, 14 + Number(htmlSize)));
        }
        return {
          ...slot,
          componentId: id(slot.componentId),
          parentId: slot.parentId === null ? null : id(slot.parentId),
          ...(typeof slot.content === 'string' ? { content: markup(slot.content) } : {}),
        };
      });
    }
    for (const kind of Object.keys(blockKeys)) {
      if (normalizedMemo[kind]?.length) normalizedMemo[kind] = normalizedMemo[kind].map(key => blockKey(kind, key));
    }
    if (Array.isArray(normalizedMemo.islands)) {
      normalizedMemo.islands = normalizedMemo.islands.map(entry => ({
        ...entry,
        token: islandKey(entry.token),
        name: islandName(entry.name, entry.token),
      }));
    }
    if (origin && normalizedMemo.origin === origin) normalizedMemo.origin = '<fixture-origin>';
    if (children !== undefined) {
      // Only the two *empty* encodings are equivalent. Keep every nonempty
      // child key and tag, and normalize the child id in the pair.
      normalizedMemo.children = Array.isArray(children)
        ? (children.length === 0 ? {} : children)
        : mapValues(children, tuple => Array.isArray(tuple) && tuple.length === 2
          ? [tuple[0], id(tuple[1])]
          : tuple);
    }
    return { ...extra, data: extractData(uploadData(data)), memo: normalizedMemo };
  }

  function lazyParams(argument, target) {
    const encoded = Buffer.from(argument, 'base64').toString('utf8');
    if (backend === 'oxwire') {
      const macAt = encoded.lastIndexOf('.');
      assert.match(encoded.slice(macAt + 1), /^[0-9a-f]{64}$/);
      const envelope = JSON.parse(encoded.slice(0, macAt));
      if (target) {
        assert.equal(envelope.id, target.id);
        assert.equal(envelope.name, target.name);
      }
      return { name: envelope.name, props: envelope.params.props };
    }
    const envelope = JSON.parse(encoded);
    assert.equal(envelope.memo.name, '__mountParamsContainer');
    assert.match(envelope.checksum, /^[0-9a-f]{64}$/);
    const props = extractData(envelope.data.forMount);
    Reflect.deleteProperty(props, 'lazy.bundle');
    Reflect.deleteProperty(props, 'defer.bundle');
    if (target) assert.equal(envelope.data.forComponent, target.name);
    // PHP's empty associative argument bag serializes as an empty list.
    return { name: envelope.data.forComponent, props: Array.isArray(props) && props.length === 0 ? {} : props };
  }

  function markup(value) {
    const parsed = protocolMarkup(value);
    for (const component of parsed.components) id(component.id);
    const html = parsed.html.replace(/(\[if (?:END)?FRAGMENT:name=([\w.-]+)\|type=slot\|id=)([\w.-]+)\|token=(\d+)(\|mode=\w+)(?:\|parent=([\w.-]+))?\]/g,
      (_, prefix, name, child, token, mode, parent) => {
        assert.equal(Number(token), crc32(name + child + (parent ?? '')), 'invalid slot pairing token');
        return prefix + child + '|token=<slot-token>' + mode + (parent ? '|parent=' + parent : '') + ']';
      })
      .replace(/(<!--\[if (?:END)?FRAGMENT:type=island\|name=)([^|]*)\|token=([\w-]+)(\|mode=\w+\]><!\[endif\]-->)/g,
        (_, prefix, name, token, suffix) => {
          const key = islandKey(token);
          return prefix + islandName(name, token) + '|token=' + key + suffix;
        })
      .replace(/(\$wire\.__lazyLoad\((?:&#039;|'))([A-Za-z0-9+/=]+)((?:&#039;|')\))/g,
        (_, before, base64, after) => before + Buffer.from(JSON.stringify(lazyParams(base64))).toString('base64') + after);
    // Replace remaining references such as ids in morph comments and wire:key,
    // respecting identifier boundaries. Do not normalize other markup.
    const re = ids.size === 0 ? null : new RegExp(
      '(?<![A-Za-z0-9])(?:' + [...ids.keys()].map(RegExp.escape ?? escapeRegExp).join('|') + ')(?![A-Za-z0-9])', 'g',
    );
    return {
      html: re ? html.replace(re, match => ids.get(match)) : html,
      components: parsed.components.map(component => ({
        id: id(component.id),
        ...(component.snapshot === undefined ? {} : { snapshot: snapshot(component.snapshot) }),
        ...(component.effects === undefined ? {} : { effects: effects(component.effects) }),
      })),
    };
  }

  function effects(value) {
    return Array.isArray(value) ? value : mapValues(value, (entry, key) => {
      if (key === 'scripts') return blocks('scripts', entry);
      if (key === 'html') return markup(entry);
      if (key === 'slotFragments' || key === 'islandFragments') return entry.map(markup);
      if (['scriptModule', 'styleModule', 'globalStyleModule'].includes(key)) {
        assert.ok(Number.isInteger(entry) && entry > 0, 'module version must be a positive integer');
        return '<content-version>';
      }
      if (key === 'childScriptModules') return entry.map(module => {
        assert.ok(Number.isInteger(module.hash) && module.hash > 0);
        return { ...module, hash: '<content-version>' };
      });
      if (key === 'dispatches') return entry.map(event => {
        switch (event.name) {
          case 'upload:finished':
            return { ...event, params: { ...event.params, tmpFilenames: event.params.tmpFilenames.map(file => upload(file, false)) } };
          case 'upload:removed':
            return { ...event, params: { ...event.params, tmpFilename: upload(event.params.tmpFilename, false) } };
          case 'upload:generatedSignedUrlForS3': {
            const { name, payload } = event.params;
            const url = new URL(payload.url);
            assert.equal(url.origin, s3Origin);
            assert.match(url.searchParams.get('X-Amz-Signature'), /^[0-9a-f]{64}$/);
            assert.equal(typeof payload.headers, 'object');
            return { ...event, params: { name, payload: { path: upload(payload.path), url: '<signed-s3-put>' } } };
          }
          case 'upload:generatedSignedUrl':
            return { ...event, params: { ...event.params, url: uploadUrl(event.params.url, 'upload') } };
          default:
            return event;
        }
      });
      if (key === 'returns') return entry.map(value => {
        if (typeof value === 'string' && /^https?:/.test(value) && s3Origin) {
          const url = new URL(value);
          if (url.origin === s3Origin) {
            assert.match(url.searchParams.get('X-Amz-Signature'), /^[0-9a-f]{64}$/);
            assert.match(url.searchParams.get('response-content-disposition'), /^attachment/);
            return '<signed-preview-url>';
          }
        }
        if (typeof value === 'string' && /^https?:\/\/.*\/preview(?:-file)?\//.test(value)) {
          return uploadUrl(value, 'preview');
        }
        return value;
      });
      return entry;
    });
  }

  const initial = markup(run.initial);
  assert.ok(initial.components.some(component => component.snapshot), 'recording has no initial snapshot');
  assert.ok(run.updates.length > 0, 'recording has no updates');
  const updates = run.updates.map(exchange => {
    const { request, response } = exchange;
    const { _token, components, ...requestBody } = request.body;
    assert.equal(_token, '<session>', 'recording must redact the real CSRF token');
    assert.ok(components.length > 0, 'update has no request components');
    if (backend === 'oxwire' && s3Origin) {
      for (const [index, requestEntry] of components.entries()) {
        const finish = requestEntry.calls.find(call => call.method === '_finishUpload');
        const result = response.body.components[index]?.effects?.dispatches?.find(event => event.name === 'upload:finished');
        if (finish && result) {
          const [incoming] = finish.params[1];
          const [pinned] = result.params.tmpFilenames;
          assert.notEqual(incoming, pinned, 'staging key must differ from pinned key');
          uploads.set(pinned, upload(incoming));
        }
      }
    }
    return {
      request: {
        ...request,
        body: { ...requestBody, components: components.map(component => ({
          ...component, snapshot: snapshot(component.snapshot),
          calls: component.calls.map(call => {
            if (call.method === '__lazyLoad') {
              return { ...call, params: [lazyParams(call.params[0], JSON.parse(component.snapshot).memo)] };
            }
            if (call.method === '_finishUpload') {
              const [name, paths, ...flags] = call.params;
              return { ...call, params: [name, paths.map(path => upload(path)), ...flags] };
            }
            if (call.method === '_removeUpload') {
              return { ...call, params: [call.params[0], upload(call.params[1], false)] };
            }
            const island = call.metadata?.island;
            if (island && defaultIslandNames.has(island.name)) {
              return { ...call, metadata: { ...call.metadata, island: { ...island, name: defaultIslandNames.get(island.name) } } };
            }
            return call;
          }),
        })) },
      },
      response: {
        ...response,
        ...(response.stream ? { stream: response.stream.map(frame => ({
          ...frame, id: id(frame.id),
          ...(frame.type === 'island' ? { islandFragment: markup(frame.islandFragment) } : {}),
        })) } : {}),
        body: {
          ...response.body,
          ...(response.body.assets === undefined ? {} : {
            assets: Array.isArray(response.body.assets) ? response.body.assets : blocks('assets', response.body.assets),
          }),
          components: response.body.components.map(component => component.skip === true
            ? { ...component, id: id(component.id) }
            : { ...component, snapshot: snapshot(component.snapshot), effects: effects(component.effects) }),
        },
      },
    };
  });
  // Raw limit outcomes are pinned for a backend. The boundary recorder
  // checks each backend's different status/frame budget before comparison.
  const boundaries = run.boundaries && { ...run.boundaries };
  if (boundaries && !compareLimits) {
    delete boundaries.limits;
    delete boundaries.transport;
  }
  return { assetSha384: run.assetSha384, initial, updates, boundaries, negative: statusClasses(run.negative) };
}

// The pinned client reacts to a failed update in only three ways
// (js/request/index.js in Livewire 4.4.11): success, the "page expired" prompt
// for 419, and the error dialog for every other non-2xx status. Negative cases
// are compared by that observable class, so a backend may answer an oversized
// body with 413 where Livewire answers 500. The raw codes stay in the fixtures.
export function statusClass(status) {
  if (status >= 200 && status < 300) return 'ok';
  if (status === 419) return 'expired';
  return 'error-dialog';
}

function statusClasses(negative) {
  if (!negative) return negative;
  return Object.fromEntries(Object.entries(negative).map(([name, status]) => [name, statusClass(status)]));
}

function escapeRegExp(value) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// Return the first mismatch. Object order is unobservable JSON structure; list
// order and every byte of the remaining HTML are checked.
function difference(left, right, path) {
  if (Object.is(left, right)) return null;
  if (left !== null && right !== null && typeof left === 'object' && typeof right === 'object'
      && Array.isArray(left) === Array.isArray(right)) {
    if (Array.isArray(left) && left.length !== right.length) {
      return `${path}: list length ${left.length} != ${right.length}`;
    }
    for (const key of new Set([...Object.keys(left), ...Object.keys(right)])) {
      const field = `${path}[${JSON.stringify(key)}]`;
      if (!Object.hasOwn(left, key)) return `${field}: missing in first recording`;
      if (!Object.hasOwn(right, key)) return `${field}: missing in second recording`;
      const mismatch = difference(left[key], right[key], field);
      if (mismatch) return mismatch;
    }
    return null;
  }
  if (path.endsWith('["html"]') && typeof left === 'string' && typeof right === 'string') {
    const a = Buffer.from(left);
    const b = Buffer.from(right);
    let offset = 0;
    while (offset < a.length && offset < b.length && a[offset] === b[offset]) offset++;
    return `${path}: HTML differs at byte ${offset}; ${JSON.stringify(a.subarray(offset, offset + 40).toString())} != ${JSON.stringify(b.subarray(offset, offset + 40).toString())}`;
  }
  return `${path}: ${JSON.stringify(left)} != ${JSON.stringify(right)}`;
}

export function compare(left, right) {
  for (const recording of [left, right]) {
    assert.equal(recording.schema, 1, 'unsupported recording schema');
    assert.ok(['php', 'oxwire'].includes(recording.provenance.backend), 'unexpected backend');
    assert.deepEqual(Object.keys(recording.bundles).sort(), ['csp', 'normal']);
  }
  assert.equal(left.case, right.case, 'compare two recordings of the same case');
  return ['normal', 'csp'].flatMap(bundle => {
    const normalize = recording => normalizeRun(recording.bundles[bundle], {
      ...recording.provenance,
      compareLimits: left.provenance.backend === right.provenance.backend,
      origin: recording.provenance.origins?.[bundle] ?? recording.provenance.origin,
    });
    const a = normalize(left);
    const b = normalize(right);
    const mismatch = difference(a, b, `${left.case}/${bundle}`);
    return mismatch ? [mismatch] : [];
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const paths = process.argv.slice(2);
  assert.equal(paths.length, 2, 'usage: compare.mjs ORACLE.json CANDIDATE.json');
  const recordings = await Promise.all(paths.map(async path => JSON.parse(await readFile(path, 'utf8'))));
  const failures = compare(...recordings);
  if (failures.length) {
    console.error(failures.join('\n'));
    process.exitCode = 1;
  } else {
    console.log(`${recordings[0].case}: normal and CSP recordings match`);
  }
}
