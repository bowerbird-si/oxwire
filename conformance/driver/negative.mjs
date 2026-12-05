import assert from 'node:assert/strict';

// These are invalid-input checks for the fixture app, not inputs for real apps.
export const invalidCases = {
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
};

export function invalidBody(name, scenario, exchange) {
  const body = structuredClone(exchange.request.body);
  const component = body.components[0];
  const original = structuredClone(component);
  assert.equal(body.components.length, 1, 'negative fixture requires a single component');
  assert.equal(exchange.response.body.components.length, 1);
  component.snapshot = exchange.response.body.components[0].snapshot;
  component.updates = {};
  component.calls = [];
  invalidCases[name](component, scenario, original);
  const encoded = JSON.stringify(body);
  if (name !== 'oversized-body') return encoded;
  // Pad valid JSON to just one byte above the configured limit.
  const pad = scenario.maxBodyBytes + 1 - Buffer.byteLength(encoded);
  assert.ok(pad > 0, 'unmodified payload must fit within the limit');
  return encoded + ' '.repeat(pad);
}
