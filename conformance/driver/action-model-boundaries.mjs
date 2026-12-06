import assert from 'node:assert/strict';

export async function assertActionModelBoundaries(page, exchange, { base, scenario, bundle, php }) {
  // Use another page so these additional exchanges don't enter the main
  // recording. This is a real config-only boot using the pinned bundle.
  const probe = await page.context().newPage();
  try {
    const path = new URL(scenario.path, base);
    path.searchParams.set('bundle', bundle);
    path.searchParams.set('script', 'config');
    const pageResponse = await probe.goto(path.href);
    assert.equal(pageResponse.status(), 200);
    assert.equal(await probe.locator('[data-update-uri]').count(), 0);
    const uri = new URL(await probe.evaluate(() => window.livewireScriptConfig.uri), path);
    assert.equal(uri.origin, base.origin);
    assert.equal(uri.pathname, scenario.customUpdate);
    await probe.waitForFunction(() => document.querySelector('#caption')?.textContent === 'None');
    const received = probe.waitForResponse(response => response.request().method() === 'POST'
      && 'x-livewire' in response.request().headers());
    await probe.locator('#select').click();
    const update = await received;
    assert.equal(update.url(), uri.href);
    assert.equal(update.status(), 200);
    await probe.waitForFunction(() => document.querySelector('#caption')?.textContent === 'Second');

    const before = await checkModelStream(probe, exchange, ['select', 'emit_frame']);
    assert.equal(before.status, 404);
    assert.equal(before.streaming, false);
    assert.deepEqual(before.frames, []);
    assert.equal(before.finalUpdate, false);

    const after = await checkModelStream(probe, exchange, ['emit_frame', 'select']);
    assert.equal(after.status, 200);
    assert.equal(after.streaming, true);
    assert.deepEqual(after.frames, ['kept']);
    assert.equal(after.finalUpdate, false);
    if (!php) assert.equal(after.tail, 'clean-eof');
    const { tail, ...committed } = after;
    const { tail: _errorBody, ...uncommitted } = before;
    return {
      scriptConfigFallback: uri.pathname,
      missingBeforeCommit: uncommitted,
      missingAfterCommit: committed,
      transport: { lateModelError: tail },
    };
  } finally {
    await probe.close();
  }
}

async function checkModelStream(page, exchange, methods) {
  const data = structuredClone(exchange.request.body);
  data.components[0].snapshot = exchange.response.body.components[0].snapshot;
  data.components[0].updates = {};
  data.components[0].calls = methods.map(method => ({
    method, params: method === 'select' ? [99] : [], metadata: {},
  }));
  return page.evaluate(async ({ url, headers, data }) => {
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
    const tail = text.replace(pattern, '');
    let envelope;
    try { envelope = JSON.parse(tail); } catch {}
    return {
      status: response.status,
      streaming: response.headers.has('x-livewire-stream'),
      frames,
      finalUpdate: Array.isArray(envelope?.components),
      // Record the transport separately without capturing the error page.
      tail: truncated ? 'truncated' : tail.trim() ? 'error-body' : 'clean-eof',
    };
  }, { url: exchange.url, headers: exchange.request.headers, data });
}
