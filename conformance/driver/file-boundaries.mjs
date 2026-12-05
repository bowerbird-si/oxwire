import assert from 'node:assert/strict';

export async function assertResponseBoundaries(page, exchange, { base, path, php }) {
  assert.equal(new URL(exchange.url).origin, base.origin);
  const control = exchange.response.body.components[0];
  assert.deepEqual(control.effects.download, {
    name: 'stream.txt', contentType: 'text/plain', content: 'b25ldHdv',
  });
  const call = (method, params = []) => {
    const data = structuredClone(exchange.request.body);
    const [component] = data.components;
    component.snapshot = control.snapshot;
    component.updates = {};
    component.calls = [{ method, params, metadata: {} }];
    // A real fetch exposes the status and already-read frames when a live
    // response body is reset, unlike an API client that buffers the body.
    // Use a separate page so the probes do not enter the successful
    // Livewire exchange recording.
    return perform(data);
  };
  const probe = await page.context().newPage();
  const perform = data => probe.evaluate(async ({ url, headers, data }) => {
    const response = await fetch(url, {
      method: 'POST', headers, body: JSON.stringify(data), redirect: 'error',
    });
    let text = '';
    let truncated = false;
    try {
      const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        text += value;
      }
    } catch {
      truncated = true;
    }
    const pattern = /({"stream":true.*?"endStream":true})/g;
    const frames = Array.from(text.matchAll(pattern), ([frame]) => JSON.parse(frame).body.content);
    let envelope;
    try {
      envelope = JSON.parse(text.replace(pattern, ''));
    } catch {}
    return {
      status: response.status,
      streaming: response.headers.has('x-livewire-stream'),
      type: response.headers.get('content-type')?.split(';')[0],
      buffering: response.headers.get('x-accel-buffering'),
      frames,
      truncated,
      envelope,
      leakedPrefix: text.includes('leak!'),
    };
  }, { url: exchange.url, headers: exchange.request.headers, data });
  const boundary = ({ status, streaming, frames, envelope }) => ({
    status,
    streaming,
    frameBytes: frames.map(frame => new TextEncoder().encode(frame).length),
    finalUpdate: Array.isArray(envelope?.components),
  });
  try {
    await probe.goto(new URL(path, base).href);
    const before = await call('stream_boundary', ['error-before']);
    assert.equal(before.status, 409);
    assert.equal(before.streaming, false);
    assert.deepEqual(before.frames, []);
    assert.equal(before.envelope?.components, undefined);
    const after = await call('stream_boundary', ['error-after']);
    assert.equal(after.status, 200);
    assert.equal(after.streaming, true);
    assert.equal(after.type, 'text/event-stream');
    assert.equal(after.buffering, 'no');
    assert.deepEqual(after.frames, ['kept']);
    assert.equal(after.envelope?.components, undefined);
    assert.equal(after.truncated, false);
    const streamLimits = {};
    for (const [mode, prefix] of [['limit-before', []], ['limit-after', ['kept']]]) {
      const over = await call('stream_boundary', [mode]);
      if (php) {
        assert.equal(over.status, 200);
        assert.equal(over.streaming, true);
        assert.deepEqual(over.frames, [...prefix, 'x'.repeat(65_536)]);
        assert.ok(over.envelope?.components);
      } else {
        assert.equal(over.status, prefix.length ? 200 : 413);
        assert.equal(over.streaming, Boolean(prefix.length));
        assert.deepEqual(over.frames, prefix);
        assert.equal(over.envelope?.components, undefined);
        assert.equal(over.truncated, false);
      }
      streamLimits[mode] = boundary(over);
    }
    const failed = await call('download_error');
    assert.equal(failed.status, 500);
    assert.equal(failed.streaming, false);
    assert.equal(failed.envelope?.components, undefined);
    if (!php) assert.equal(failed.leakedPrefix, false);
    const oversized = await call('download_over_limit');
    assert.equal(oversized.status, php ? 200 : 413);
    assert.equal(oversized.streaming, false);
    assert.deepEqual(oversized.envelope?.components?.[0]?.effects.download, php
      ? { name: 'limit.txt', contentType: 'text/plain', content: 'b25ldHdvIQ==' }
      : undefined);
    const recovered = await call('session_check');
    assert.equal(recovered.status, 200);
    assert.equal(recovered.streaming, false);
    assert.equal(JSON.parse(recovered.envelope.components[0].snapshot).data.result, 'persisted');
    await probe.waitForFunction(() => window.Livewire?.all().length === 1);
    const handled = await probe.evaluate(() => new Promise(resolve => {
      window.Livewire.interceptRequest(({ onError }) => {
        onError(({ response, preventDefault }) => {
          preventDefault();
          resolve(response.status);
        });
      });
      window.Livewire.first().stream_boundary('error-after').catch(() => {});
    }));
    assert.equal(handled, 200);
    await probe.waitForFunction(() => document.querySelector('#primary').textContent === 'first kept');
    await probe.locator('#session').click();
    await probe.waitForFunction(() => document.querySelector('#result').textContent === 'persisted');
    return {
      preCommitError: boundary(before),
      postCommitError: boundary(after),
      downloadError: boundary(failed),
      clientRecovery: recovered.status,
      limits: { ...streamLimits, download: boundary(oversized) },
    };

  } finally {
    await probe.close();
  }
}
