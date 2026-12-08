import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { compare, extractData, statusClass } from './compare.mjs';
import { protocolMarkup } from './html.mjs';

const fixture = JSON.parse(readFileSync(new URL('../fixtures/counter.json', import.meta.url)));
const edits = change => {
  const recording = structuredClone(fixture);
  change(recording.bundles.normal, recording);
  return recording;
};

test('both pinned browser recordings compare against themselves', () => {
  assert.deepEqual(compare(fixture, fixture), []);
  for (const run of Object.values(fixture.bundles)) {
    assert.equal(run.updates.length, 2);
    assert.deepEqual(run.updates[0].request.body.components[0].updates, { count: '3' });
    assert.equal(run.updates[1].request.body.components[0].calls[0].method, 'increment');
    assert.deepEqual(run.negative, {
      'flipped-checksum': 419, 'locked-path': 419, 'lifecycle-hook': 500, 'tuple-update': 419, 'oversized-body': 500,
      'too-many-components': 500, 'too-many-calls': 500, 'over-depth': 500, 'empty-batch': 404,
      'malformed-call': 404, 'mixed-argument-keys': 404, 'unknown-action': 419, 'unknown-property': 500,
    });
  }
  assert.notEqual(fixture.bundles.normal.assetSha384, fixture.bundles.csp.assetSha384);
});

test('page effects record actual entanglement and rejected writes', () => {
  const page = JSON.parse(readFileSync(new URL('../fixtures/page-effects.json', import.meta.url)));
  assert.deepEqual(compare(page, page), []);
  assert.equal(page.bundles.normal.updates.length, 2);
  assert.deepEqual(page.bundles.normal.updates[1].request.body.components[0].updates, {
    'profile.name': 'Bound from Alpine',
  });
  assert.equal(page.bundles.csp.updates.length, 1);
  for (const bundle of Object.values(page.bundles)) {
    assert.deepEqual(bundle.negative, { 'locked-path': 419, 'unknown-property': 500 });
  }
});

test('unwrap only snapshot data tuples, recursively', () => {
  assert.deepEqual(extractData([{ nested: [[null, { s: 'mdl', key: 42 }], [1, null]] }, { s: 'arr' }]),
    { nested: [null, [1, null]] });
  assert.deepEqual(extractData([1, { notASynth: true }]), [1, { notASynth: true }]);
});

test('strip real protocol attributes without changing HTML or comments', () => {
  const html = `<div title='wire:id="fake"' wire:id = "real"\n wire:effects='[]'>\r\n<!--[if BLOCK]><![endif]--></div>`;
  assert.deepEqual(protocolMarkup(html), {
    html: `<div title='wire:id="fake"'>\r\n<!--[if BLOCK]><![endif]--></div>`,
    components: [{ id: 'real', effects: [] }],
  });
});

test('allow documented memo differences and backend-local identities only', () => {
  const candidate = structuredClone(fixture);
  candidate.provenance.backend = 'oxwire';
  const originalOrigin = candidate.provenance.origin;
  const newOrigin = 'http://localhost:9000';
  candidate.provenance.origin = newOrigin;
  for (const run of Object.values(candidate.bundles)) {
    run.initial = run.initial.replaceAll(fixture.provenance.origin.replaceAll('/', '\\/'), newOrigin.replaceAll('/', '\\/'));
    const originalId = protocolMarkup(run.initial).components[0].id;
    const substituteId = 'another-component-id';
    run.initial = run.initial.replaceAll(originalId, substituteId);
    for (const exchange of run.updates) {
      for (const component of [...exchange.request.body.components, ...exchange.response.body.components]) {
        const snap = JSON.parse(component.snapshot);
        if (snap.memo.origin === originalOrigin) snap.memo.origin = newOrigin;
        snap.checksum = 'replacement';
        snap.memo.id = substituteId;
        snap.memo.release = 'another-version';
        snap.memo.children = {};
        snap.memo.bind = { session: 'opaque' };
        snap.memo.kids = {};
        component.snapshot = JSON.stringify(snap);
        if (typeof component.effects?.html === 'string') {
          component.effects.html = component.effects.html.replaceAll(originalId, substituteId);
        }
      }
    }
  }
  assert.deepEqual(compare(fixture, candidate), []);
});

test('report request, HTML, snapshot, effect and status regressions', () => {
  const changes = [
    [run => { run.updates[0].request.body.components[0].updates.count = '9'; }, /request.*updates.*count/],
    [run => { run.updates[1].request.body.components[0].calls[0].method = 'other'; }, /request.*calls.*method/],
    [run => { run.initial = run.initial.replace('<!--[if BLOCK]>', '<!--[if OTHER]>'); }, /HTML differs at byte/],
    [run => { run.initial = run.initial.replace('&quot;count&quot;:0', '&quot;count&quot;:9'); }, /snapshot.*data.*count/],
    [run => { run.updates[0].response.body.components[0].effects.extra = 'effect'; }, /effects.*extra/],
    [run => { run.negative['flipped-checksum'] = 400; }, /negative.*flipped-checksum/],
    [run => {
      const component = run.updates[0].response.body.components[0];
      const snap = JSON.parse(component.snapshot);
      snap.memo.guard = 'not-allowlisted';
      component.snapshot = JSON.stringify(snap);
    }, /memo.*guard/],
  ];
  for (const [change, expected] of changes) {
    const failures = compare(fixture, edits(change));
    assert.equal(failures.length, 1);
    assert.match(failures[0], expected);
  }
});

test('negative statuses compare by the client reaction, not the exact code', () => {
  assert.equal(statusClass(200), 'ok');
  assert.equal(statusClass(419), 'expired');
  for (const code of [403, 404, 413, 429, 500]) assert.equal(statusClass(code), 'error-dialog');
  assert.deepEqual(compare(fixture, edits(run => {
    run.negative['too-many-components'] = 413;
    run.negative['too-many-calls'] = 413;
    run.negative['over-depth'] = 413;
  })), []);
  assert.deepEqual(compare(fixture, edits(run => { run.negative['oversized-body'] = 413; })), []);
  assert.deepEqual(compare(fixture, edits(run => { run.negative['lifecycle-hook'] = 404; })), []);
  assert.equal(compare(fixture, edits(run => { run.negative['locked-path'] = 500; })).length, 1);
});

test('unlisted events must open the error dialog instead of expiring the page', () => {
  const oracle = JSON.parse(readFileSync(new URL('../fixtures/events.json', import.meta.url)));
  const candidate = structuredClone(oracle);
  for (const run of Object.values(oracle.bundles)) {
    assert.equal(run.negative['unlisted-event'], 500);
    assert.equal(run.negative['malformed-event-params'], 404);
  }
  candidate.bundles.normal.negative['unlisted-event'] = 419;
  const failures = compare(oracle, candidate);
  assert.equal(failures.length, 1);
  assert.match(failures[0], /negative.*unlisted-event.*error-dialog.*expired/);
});

test('file boundaries compare exact shared statuses and pin backend-specific limits', () => {
  const oracle = JSON.parse(readFileSync(new URL('../fixtures/streaming.json', import.meta.url)));
  const candidate = structuredClone(oracle);
  const boundary = candidate.bundles.normal.boundaries;

  assert.deepEqual(boundary.postCommitError, {
    status: 200, streaming: true, frameBytes: [4], finalUpdate: false,
  });
  boundary.limits.download.status = 413;
  assert.match(compare(oracle, candidate)[0], /boundaries.*limits.*download.*status/);

  candidate.provenance.backend = 'oxwire';
  assert.deepEqual(compare(oracle, candidate), []);
  boundary.preCommitError.status = 500;
  assert.match(compare(oracle, candidate)[0], /boundaries.*preCommitError.*status/);
});

test('model boundaries compare commitment and pin backend-specific stream tails separately', () => {
  const model = JSON.parse(readFileSync(new URL('../fixtures/request-followups.json', import.meta.url)));
  // Use requests without backend-specific lazy containers to isolate the
  // boundary comparator from the PHP and Oxwire snapshot encodings.
  const oracle = JSON.parse(readFileSync(new URL('../fixtures/streaming.json', import.meta.url)));
  for (const bundle of Object.keys(oracle.bundles)) {
    oracle.bundles[bundle].boundaries = model.bundles[bundle].boundaries;
  }
  const candidate = structuredClone(oracle);
  const boundary = candidate.bundles.normal.boundaries;

  assert.equal(boundary.missingBeforeCommit.status, 404);
  assert.equal(boundary.missingAfterCommit.status, 200);
  assert.deepEqual(boundary.missingAfterCommit.frames, ['kept']);
  assert.equal(boundary.missingAfterCommit.finalUpdate, false);
  assert.equal(boundary.scriptConfigFallback, '/orchard/fixture/actions');

  boundary.transport.lateModelError = 'error-body';
  assert.match(compare(oracle, candidate)[0], /boundaries.*transport.*lateModelError/);
  candidate.provenance.backend = 'oxwire';
  assert.deepEqual(compare(oracle, candidate), []);

  boundary.missingBeforeCommit.status = 403;
  assert.match(compare(oracle, candidate)[0], /boundaries.*missingBeforeCommit.*status/);
});

test('compare empty lazy mount prop bags without hiding nonempty props', () => {
  const oracle = JSON.parse(readFileSync(new URL('../fixtures/request-followups.json', import.meta.url)));
  const candidate = structuredClone(oracle);
  const call = candidate.bundles.normal.updates[0].request.body.components[0].calls[0];
  const envelope = JSON.parse(Buffer.from(call.params[0], 'base64'));
  assert.deepEqual(extractData(envelope.data.forMount), []);

  envelope.data.forMount = [{}, { s: 'arr' }];
  call.params[0] = Buffer.from(JSON.stringify(envelope)).toString('base64');
  assert.deepEqual(compare(oracle, candidate), []);

  envelope.data.forMount[0] = { unexpected: 'prop' };
  call.params[0] = Buffer.from(JSON.stringify(envelope)).toString('base64');
  assert.match(compare(oracle, candidate)[0], /calls.*props.*unexpected/);
});

test('normalize island tokens consistently in markers, memos, and call targets', () => {
  function recording(backend, name, token = name) {
    const candidate = structuredClone(fixture);
    candidate.provenance.backend = backend;
    for (const run of Object.values(candidate.bundles)) {
      const metadata = `type=island|name=${name}|token=${token}|mode=morph`;
      const fragment = `<!--[if FRAGMENT:${metadata}]><![endif]--><p>island</p><!--[if ENDFRAGMENT:${metadata}]><![endif]-->`;
      run.initial += fragment;
      const exchange = run.updates[0];
      const component = exchange.request.body.components[0];
      const snapshot = JSON.parse(component.snapshot);
      snapshot.memo.islands = [{ name, token }];
      if (backend === 'oxwire') {
        snapshot.memo.oxwireIslandBindingIds = ['a'.repeat(32)];
        snapshot.memo.oxwireIslandParents = [[]];
        snapshot.memo.oxwireIslandDescriptors = [Buffer.from('OXRS\x01').toString('base64')];
      }
      component.snapshot = JSON.stringify(snapshot);
      component.calls.push({ method: '$refresh', params: [], metadata: { island: { name, mode: 'morph' } } });
      exchange.response.body.components[0].effects.islandFragments = [fragment];
    }
    return candidate;
  }
  const oracle = recording('php', '12345678-1');
  const candidate = recording('oxwire', 'b'.repeat(64), 'b'.repeat(64) + '-' + 'd'.repeat(32));
  assert.deepEqual(compare(oracle, candidate), []);
  const missing = structuredClone(candidate);
  const component = missing.bundles.normal.updates[0].request.body.components[0];
  const snapshot = JSON.parse(component.snapshot);
  snapshot.memo.oxwireIslandDescriptors = [];
  component.snapshot = JSON.stringify(snapshot);
  assert.throws(() => compare(oracle, missing), /each mounted occurrence must have a descriptor/);
  snapshot.memo.oxwireIslandDescriptors = [Buffer.from('OXRS\x01').toString('base64')];
  snapshot.memo.oxwireIslandBindingIds = [null];
  component.snapshot = JSON.stringify(snapshot);
  assert.throws(() => compare(oracle, missing), /string/);
  delete snapshot.memo.oxwireIslandBindingIds;
  component.snapshot = JSON.stringify(snapshot);
  assert.throws(() => compare(oracle, missing), /each mounted occurrence must have a binding/);
  const response = candidate.bundles.normal.updates[0].response.body.components[0];
  response.effects.islandFragments[0] = response.effects.islandFragments[0].replace('d'.repeat(32), 'c'.repeat(32));
  assert.match(compare(oracle, candidate)[0], /islandFragments/);
});
