import assert from 'node:assert/strict';

// These are invalid-input checks for the fixture app, not inputs for real apps.
const invalidCases = {
  'unlisted-model-attribute'(component) {
    component.updates['draft.secret'] = 'not writable';
  },
  'flipped-checksum'(component) {
    // Change the checksum's first byte without re-encoding the signed payload.
    const snapshot = JSON.parse(component.snapshot);
    assert.match(snapshot.checksum, /^[a-f0-9]{2,}$/i);
    const byte = (parseInt(snapshot.checksum.slice(0, 2), 16) ^ 1).toString(16).padStart(2, '0');
    component.snapshot = component.snapshot.replace(snapshot.checksum, byte + snapshot.checksum.slice(2));
  },
  'locked-path'(component, scenario) {
    component.updates[scenario.lockedPath] = 'fixture';
  },
  'lifecycle-hook'(component, scenario, original) {
    component.calls.push({ ...original.calls[0], method: scenario.hook, params: [] });
  },
  'tuple-update'(component, scenario) {
    // An inert, unknown metadata marker on an integer property.
    component.updates[scenario.typedPath] = [1, { s: 'fixture-invalid' }];
  },
  'oversized-body'() {},
  'empty-batch'(_component, _scenario, _original, body) {
    body.components = [];
  },
  'too-many-components'(component, _scenario, _original, body) {
    body.components = Array(201).fill(component);
  },
  'too-many-calls'(component) {
    component.calls = Array(51).fill(call('$commit', []));
  },
  'over-depth'(component) {
    component.updates[Array(11).fill('nest').join('.')] = 1;
  },
  'mixed-argument-keys'(component) {
    component.calls.push(call('increment', { 0: 1, named: 1 }));
  },
  'malformed-call'(component) {
    component.calls = [{ method: 7, params: [] }];
  },
  'unknown-action'(component) {
    component.calls.push(call('fixture_unknown', []));
  },
  'unknown-property'(component) {
    component.updates.fixture_unknown = 1;
  },
  'denied-typed-action'(component) {
    component.calls.push(call('gated', [0]));
  },
  'reactive-mutation'(component) {
    component.calls.push(call('mutate', []));
  },
  'unlisted-event'(component) {
    component.calls.push(call('__dispatch', ['fixture-unlisted', []]));
  },
  'malformed-event-params'(component) {
    component.calls.push(call('__dispatch', ['notice.7', 1]));
  },
  'missing-json-argument'(component) {
    component.calls.push(call('json_argument', []));
  },
  's3-multiple-files'(component) {
    const file = { name: 'pixel.png', type: 'image/png', size: 68 };
    component.calls.push(call('_startUpload', ['photos', [file, file], true]));
  },
  'invalid-upload-handle'(component) {
    component.calls.push(call('_finishUpload', ['photo', ['fixture-invalid'], false, false]));
  },
  'denied-action'(component) {
    component.calls.push(call('denied_action', []));
  },
};

const call = (method, params) => ({ method, params, metadata: {} });

export function negativeResult(name, { status, json }, { php }) {
  if (name === 'missing-json-argument') {
    assert.equal(status, 200);
    const effects = json.components[0].effects;
    assert.deepEqual(effects.returns, [null]);
    assert.deepEqual(effects.returnsMeta[0], { status: 500 });
    assert.ok(!Object.hasOwn(effects, 'html'));
  } else if (['denied-action', 'denied-typed-action', 'invalid-upload-handle'].includes(name)) {
    assert.equal(status, 403);
  } else if (['malformed-event-params', 'empty-batch', 'malformed-call', 'mixed-argument-keys'].includes(name)) {
    assert.equal(status, 404);
  } else if (['too-many-components', 'too-many-calls', 'over-depth'].includes(name)) {
    // The pinned Livewire version treats these limits as server errors.
    // Oxwire returns 413 and leaves the same error dialog in the browser.
    assert.equal(status, php ? 500 : 413, name);
  } else if (name === 'unknown-property') {
    assert.equal(status, 500, name);
  } else if (name === 'unknown-action') {
    assert.equal(status, 419, name);
  } else {
    assert.ok(status >= 400, `${name}: expected rejection of the input, got HTTP ${status}`);
  }
  return status;
}

export function invalidBody(name, scenario, exchange) {
  const body = structuredClone(exchange.request.body);
  const component = body.components[0];
  const original = structuredClone(component);
  assert.equal(body.components.length, 1, 'negative fixture requires a single component');
  assert.equal(exchange.response.body.components.length, 1);
  component.snapshot = exchange.response.body.components[0].snapshot;
  component.updates = {};
  component.calls = [];
  invalidCases[name](component, scenario, original, body);
  const encoded = JSON.stringify(body);
  if (name !== 'oversized-body') return encoded;
  // Pad valid JSON to just one byte above the configured limit.
  const pad = scenario.maxBodyBytes + 1 - Buffer.byteLength(encoded);
  assert.ok(pad > 0, 'unmodified payload must fit within the limit');
  return encoded + ' '.repeat(pad);
}
