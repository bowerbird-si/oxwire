import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, readFile, stat, utimes, writeFile } from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import { chromium } from 'playwright';
import { initialMarkup, protocolMarkup } from './html.mjs';
import { invalidBody, negativeResult } from './negative.mjs';
import { assertResponseBoundaries } from './file-boundaries.mjs';
import { assertActionModelBoundaries } from './action-model-boundaries.mjs';

const { values: options } = parseArgs({
  options: {
    base: { type: 'string' },
    'csp-base': { type: 'string' },
    case: { type: 'string', default: 'counter' },
    out: { type: 'string' },
    php: { type: 'boolean', default: false },
  },
});
assert.ok(options.base && options.out, 'usage: record.mjs --base URL --out FILE [--case ID] [--php]');
assert.match(options.case, /^[a-z0-9-]+$/);
const bases = { normal: new URL(options.base), csp: new URL(options['csp-base'] ?? options.base) };
const base = bases.normal;
const scenario = JSON.parse(await readFile(new URL(`../cases/${options.case}.json`, import.meta.url), 'utf8'));
assert.equal(scenario.id, options.case);
for (const origin of Object.values(bases)) {
  assert.ok(['http:', 'https:'].includes(origin.protocol) && !origin.username && !origin.password, 'expected an HTTP(S) fixture origin');
  assert.equal(new URL(scenario.path, origin).origin, origin.origin, 'scenario path must stay on the fixture origin');
  if (scenario.negative || scenario.responseBoundaries || scenario.uploadConfiguration) {
    assert.ok(['127.0.0.1', '[::1]', 'localhost'].includes(origin.hostname),
      'cases with invalid-input checks require a loopback fixture server');
  }
}

const sha384 = bytes => createHash('sha384').update(bytes).digest('hex');
const browser = await chromium.launch();
const provenance = {
  generator: 'conformance/driver/record.mjs',
  backend: options.php ? 'php' : 'oxwire',
  origin: base.origin,
  ...(bases.csp.origin === base.origin ? {} : { origins: { csp: bases.csp.origin } }),
  ...(scenario.id === 'uploads-s3' ? { s3Origin: process.env.OXWIRE_FIXTURE_S3_ENDPOINT } : {}),
  node: process.version,
  chromium: browser.version(),
};

try {
  if (options.php) {
    const response = await fetch(new URL('/fixture-provenance', base), { redirect: 'error' });
    assert.ok(response.ok, 'PHP oracle provenance endpoint is unavailable');
    Object.assign(provenance, await response.json());
    assert.match(provenance.framework, /^v?13\./);
    assert.equal(provenance.debug, false, 'oracle must report production errors');
  }

  const bundles = {};
  for (const bundle of ['normal', 'csp']) {
    bundles[bundle] = await record(bundle);
  }
  const redact = (_, value) => {
    if (provenance.s3Origin && typeof value === 'string' && value.startsWith(provenance.s3Origin + '/')) {
      // The scope remains available for shape checks. Nothing in a recording
      // is replayable against a running bucket or application.
      return value.replace(/X-Amz-Credential=[^%&]+(%2f)/i, 'X-Amz-Credential=fixture-key$1');
    }
    return value;
  };
  await writeFile(options.out, JSON.stringify({ schema: 1, case: scenario.id, provenance, bundles }, redact, 2) + '\n');
} finally {
  await browser.close();
}

async function fixturePage(bundle, inspect) {
  const base = bases[bundle];
  const context = await browser.newContext({ locale: 'en-US', timezoneId: 'UTC', serviceWorkers: 'block' });
  try {
    const page = await context.newPage();
    if (scenario.steps.some(step => 'broadcast' in step)) {
      // Fake only the Echo transport. The pinned Livewire bundle still
      // registers the subscriptions and emits the wire calls itself.
      await page.addInitScript(() => {
        const subscriptions = new Map();
        const channel = (kind, name) => ({
          listen(event, callback) { subscriptions.set([kind, name, event].join(':'), callback); },
          stopListening(event) { subscriptions.delete([kind, name, event].join(':')); },
        });
        window.Echo = {
          channel: name => channel('channel', name),
          private: name => channel('private', name),
          join: name => channel('presence', name),
          leave() {},
          socketId: () => 'fixture-socket',
        };
        window.fixtureBroadcast = (name, data) => {
          const callback = subscriptions.get(name);
          if (!callback) throw new Error('No Echo subscription for ' + name);
          callback(data);
        };
      });
    }
    page.setDefaultTimeout(10_000);
    const scripts = new Map();
    const updates = [];
    const errors = [];
    const inFlight = new Set();
    let lastNetwork = performance.now();
    const done = request => {
      inFlight.delete(request);
      lastNetwork = performance.now();
    };
    page.on('requestfinished', done);
    page.on('requestfailed', done);
    page.on('pageerror', error => errors.push(error.message));
    page.on('response', response => {
      if (response.request().resourceType() === 'script') scripts.set(response.url(), response);
    });
    page.on('request', request => {
      inFlight.add(request);
      lastNetwork = performance.now();
      const headers = request.headers();
      if (request.method() !== 'POST' || !('x-livewire' in headers)) return;
      if (scenario.largeAction && request.postDataBuffer()?.length > scenario.negative.maxBodyBytes) return;
      // Keep requests in dispatch order even when their responses finish in a different order.
      updates.push(capture(request, headers).catch(error => ({ error })));
    });

    const url = new URL(scenario.path, base);
    url.searchParams.set('bundle', bundle);
    const response = await page.goto(url.href);
    assert.equal(new URL(response.url()).origin, base.origin, 'fixture navigated to a different origin');
    assert.equal(response.status(), 200, `${scenario.id} (${bundle}): initial page`);
    if (scenario.cacheHeaders) assertCacheHeaders(await response.allHeaders());
    const region = initialMarkup(await response.text(), scenario.id);
    // Blade's synthetic @extends wrapper adds padding around the only slot.
    // Keep component HTML and every update byte intact.
    const markup = scenario.pageEffects ? region.trim() : region;
    assert.ok(protocolMarkup(markup).components.some(component => component.snapshot), 'initial snapshot missing');
    const script = page.locator('script[src][data-update-uri]');
    if (scenario.customUpdate) {
      const uri = new URL(await script.getAttribute('data-update-uri'), response.url());
      assert.equal(uri.origin, base.origin);
      assert.equal(uri.pathname, scenario.customUpdate);
    }
    const assetUrl = new URL(await script.getAttribute('src'), response.url());
    assert.equal(assetUrl.origin, base.origin, 'backend must serve its own Livewire bundle');
    const asset = scripts.get(assetUrl.href);
    assert.ok(asset?.ok(), 'browser did not load the Livewire asset');
    const assetSha384 = sha384(await asset.body());
    const filename = bundle === 'csp' ? 'livewire.csp.min.js' : 'livewire.min.js';
    const vendored = await readFile(new URL(`../../crates/oxwire/assets/livewire/${filename}`, import.meta.url));
    assert.equal(assetSha384, sha384(vendored), `${bundle} asset differs from the checked-in bundle`);
    if (scenario.customScript) {
      assert.equal(assetUrl.pathname, scenario.customScript);
      assert.equal(asset.headers()['x-fixture-script-route'], 'custom');
      assert.equal(await script.evaluate(el => el.nonce), scenario.scriptNonce);
    }
    if (!options.php) {
      const expected = 'sha384-' + createHash('sha384').update(vendored).digest('base64');
      assert.equal(await script.getAttribute('integrity'), expected);
      assert.equal(asset.headers()['cache-control'], scenario.customScript
        ? 'private, no-cache' : 'public, max-age=31536000, immutable');
      const etag = asset.headers().etag;
      assert.ok(etag, 'framework asset must have an ETag');
      const conditional = await context.request.get(assetUrl.href, { headers: { 'if-none-match': etag } });
      assert.equal(conditional.status(), 304);
      if (scenario.customScript) {
        assert.equal(conditional.headers()['x-fixture-script-route'], 'custom');
      }
    }
    await page.waitForFunction(() => window.Livewire?.all().length > 0);
    if (scenario.pageEffects) {
      assert.equal(response.headers()['x-fixture-page'], 'mutated');
      assert.equal(await script.getAttribute('data-fixture-script'), 'fixture');
      assert.ok(await script.evaluate(el => el.hasAttribute('data-no-progress-bar')));
      assert.equal(await script.evaluate(el => el.nonce), 'fixture-page-effects');
      assert.equal(await page.locator('style[data-livewire-style]').evaluate(el => el.nonce), 'fixture-page-effects');
      for (const selector of [
        'script[src$="/build/page-effects.js"]', 'link[rel="stylesheet"][href$="/build/page-effects.css"]',
      ]) assert.equal(await page.locator(selector).getAttribute('data-navigate-track'), 'reload');
      const observed = await page.locator('#client-expressions').evaluate(el => {
        const id = el.closest('[wire\\:id]').getAttribute('wire:id');
        return [el.dataset.lookup === `window.Livewire.find('${id}')`,
          el.dataset.binding === `window.Livewire.find('${id}').entangle('profile.name').live`];
      });
      assert.deepEqual(observed, [true, true]);
      const styles = await page.locator('head style[id]').evaluateAll(els => els.map(el => el.id));
      assert.deepEqual(styles, ['loop-asset', 'ordinary-asset']);
      assert.equal(await page.locator('[x-persist]').getAttribute('x-persist'), '42');
      const next = await page.request.get(new URL('/page-effects-next?bundle=' + bundle, base).href);
      assert.equal(next.status(), 200);
      const html = await next.text();
      assert.match(html, /<html>\s*<!-- Livewire Styles -->|<html>\s*<style/);
      assert.match(html, /<script[^>]+data-update-uri=/);
      assert.match(html, /x-persist="42"/);
    }
    const idle = async expected => {
      const deadline = performance.now() + 10_000;
      do {
        if (!inFlight.size && performance.now() - lastNetwork >= 500
            && (expected === undefined || updates.length >= expected)) {
          return completedUpdates(updates, expected);
        }
        await delay(25);
      } while (performance.now() < deadline);
      throw new Error(`network did not settle (expected updates: ${expected ?? 'any'}, saw: ${updates.length})`);
    };
    const result = await inspect({ page, markup, assetSha384, idle });
    assert.deepEqual(errors, [], `${scenario.id} (${bundle}): browser errors`);
    return result;
  } finally {
    await context.close();
  }
}

function assertCacheHeaders(headers) {
  assert.equal(headers.pragma, 'no-cache');
  assert.equal(headers.expires, 'Fri, 01 Jan 1990 00:00:00 GMT');
  assert.deepEqual(headers['cache-control'].split(',').map(directive => directive.trim()).sort(),
    ['max-age=0', 'must-revalidate', 'no-cache', 'no-store', 'private']);
}

async function capture(request, headers) {
  const response = await request.response();
  assert.ok(response, 'update has no HTTP response');
  if (scenario.cacheHeaders) assertCacheHeaders(await response.allHeaders());
  const exchange = {
    cacheControl: response.headers()['cache-control'],
    url: request.url(),
    request: {
      method: request.method(),
      headers: { 'content-type': headers['content-type'], 'x-livewire': headers['x-livewire'] },
      body: request.postDataJSON(),
    },
  };
  if (scenario.steps.some(step => step.requestError && step.status === response.status())) {
    // Record the exact status without keeping or comparing diagnostic bodies.
    return { ...exchange, response: { status: response.status(), body: { components: [] } } };
  }
  let data = await response.text();
  let stream;
  if (response.headers()['x-livewire-stream']) {
    assert.equal(response.headers()['content-type'].split(';')[0], 'text/event-stream');
    assert.equal(response.headers()['x-accel-buffering'], 'no');
    if (!options.php) assert.match(data, /^[\x00-\x7f]+$/);
    stream = [...data.matchAll(/({"stream":true.*?"endStream":true})/g)].map(([frame]) => JSON.parse(frame).body);
    assert.ok(stream.length > 0, 'Livewire stream did not send any frames');
    data = data.replace(/({"stream":true.*?"endStream":true})/g, '');
  }
  let body;
  try {
    body = JSON.parse(data);
  } catch {
    // Do not leak an accidental exception page into a committed fixture.
    throw new Error(`update returned non-JSON (HTTP ${response.status()})`);
  }
  if (scenario.responseHook) assert.equal(body.fixtureHook, true);
  return { ...exchange, response: { status: response.status(), body, ...(stream === undefined ? {} : { stream }) } };
}

async function completedUpdates(updates, expected) {
  if (expected !== undefined) assert.equal(updates.length, expected, 'unexpected extra update');
  const exchanges = await Promise.all(updates);
  for (const exchange of exchanges) {
    if (exchange.error) throw exchange.error;
    const expectedError = scenario.steps.some(step => step.requestError && step.status === exchange.response.status);
    if (!expectedError) assert.equal(exchange.response.status, 200, 'browser update status');
    assert.ok(Array.isArray(exchange.response.body.components), 'update did not return components');
  }
  return exchanges;
}

async function record(bundle) {
  const base = bases[bundle];
  const cleanup = scenario.uploadConfiguration ? await seedUploadCleanup(bundle) : null;
  const positive = await fixturePage(bundle, async ({ page, idle, markup, assetSha384 }) => {
    const ingress = [];
    if (cleanup) page.on('response', response => {
      if (response.request().method() === 'POST'
        && /\/(?:upload|upload-file)\?/.test(response.url())) ingress.push(response);
    });
    for (const step of scenario.steps) {
      if (step.bundle !== undefined && step.bundle !== bundle) continue;
      if ('type' in step) {
        const input = page.locator(step.type);
        await input.selectText();
        await input.pressSequentially(step.value);
      } else if ('visit' in step) {
        const url = new URL(step.visit, base);
        assert.equal(url.origin, base.origin, 'scenario navigation must stay on the fixture origin');
        url.searchParams.set('bundle', bundle);
        const response = await page.goto(url.href);
        assert.equal(new URL(response.url()).origin, base.origin);
        assert.equal(response.status(), 200);
        await page.waitForFunction(() => window.Livewire?.all().length > 0);
      } else if ('upload' in step) {
        const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACklEQVR4nGNgAAIAAAUAAen63NgAAAAASUVORK5CYII=', 'base64');
        await page.locator(step.upload).setInputFiles(step.files.map(name => ({
          name, mimeType: 'image/png', buffer: step.invalid ? Buffer.from('not an image') : png,
        })));
      } else if ('cancelUpload' in step) {
        const observed = page.waitForRequest(request => request.method() === 'POST'
          && /\/(?:upload|upload-file)\?/.test(request.url()));
        const uploadRoute = /\/(?:upload|upload-file)\?/;
        let release;
        const held = new Promise(resolve => { release = resolve; });
        await page.route(uploadRoute, async route => {
          await held;
          await route.abort().catch(() => {});
        });
        try {
          await page.evaluate(field => {
            document.querySelector('#' + field).addEventListener('livewire-upload-cancel', () => {
              document.querySelector('#' + field).dataset.cancelled = 'yes';
            }, { once: true });
          }, step.cancelUpload);
          await page.locator('#' + step.cancelUpload).setInputFiles({
            name: 'cancel.png', mimeType: 'image/png', buffer: Buffer.from([1, 2, 3]),
          });
          await observed;
          await page.evaluate(field => { window.Livewire.first().$cancelUpload(field); }, step.cancelUpload);
          await page.waitForFunction(field => document.querySelector('#' + field).dataset.cancelled === 'yes', step.cancelUpload);
        } finally {
          release();
          await page.unroute(uploadRoute);
        }
      } else if ('s3PreviewUpload' in step) {
        const signed = await page.evaluate(() => window.Livewire.first().preview());
        const url = new URL(signed);
        const origin = options.php ? process.env.OXWIRE_FIXTURE_S3_ENDPOINT : base.origin;
        assert.equal(url.origin, origin);
        const before = await page.request.get(url.href);
        assert.equal(before.status(), 200);
        assert.match(before.headers()['content-disposition'], /^attachment/);
        if (!options.php) {
          const [start] = await idle();
          const event = start.response.body.components[0].effects.dispatches
            .find(event => event.name === 'upload:generatedSignedUrlForS3');
          assert.ok(event);
          const url = new URL(event.params.payload.url);
          assert.equal(url.origin, process.env.OXWIRE_FIXTURE_S3_ENDPOINT);
          assert.ok(url.searchParams.get('X-Amz-SignedHeaders').split(';').includes('content-length'));
          assert.ok(!Object.keys(event.params.payload.headers).some(key => key.toLowerCase() === 'content-length'));
          const original = await before.body();
          const mismatch = await page.request.put(url.href, {
            data: Buffer.concat([original, Buffer.from([0])]), headers: event.params.payload.headers,
          });
          assert.equal(mismatch.status(), 403);
          const retry = await page.request.put(url.href, {
            data: Buffer.alloc(original.length), headers: event.params.payload.headers,
          });
          assert.equal(retry.status(), 200);
          const after = await page.request.get(signed);
          assert.equal(after.status(), 200);
          assert.deepEqual(await after.body(), original);

          // Issue no URL for a declaration above the field's one KiB cap.
          const latest = (await idle()).at(-1);
          const send = body => page.request.post(latest.url, {
            headers: latest.request.headers, data: body, maxRedirects: 0,
          });
          const payload = structuredClone(latest.request.body);
          const [component] = payload.components;
          component.snapshot = latest.response.body.components[0].snapshot;
          component.updates = {};
          const file = { name: 'fixture.png', type: 'image/png', size: 1025 };
          component.calls = [{ method: '_startUpload', params: ['photo', [file], false], metadata: {} }];
          assert.equal((await send(payload)).status(), 422);

          // Even when the length is correct, finalize must detect the actual type.
          const text = Buffer.from('not a PNG');
          file.size = text.length;
          const begin = await send(payload);
          assert.equal(begin.status(), 200);
          const uploaded = (await begin.json()).components[0];
          const [{ params: { payload: staged } }] = uploaded.effects.dispatches;
          const result = await page.request.put(staged.url, {
            data: text, headers: { ...staged.headers, 'content-type': 'image/png' },
          });
          assert.equal(result.status(), 200);
          component.snapshot = uploaded.snapshot;
          component.calls = [{ method: '_finishUpload', params: ['photo', [staged.path], false, false], metadata: {} }];
          assert.equal((await send(payload)).status(), 422);
        }
      } else if (step.uploadConfiguration) {
        const [response] = ingress;
        assert.equal(response.status(), 200);
        assert.equal(response.headers()['x-fixture-upload'], 'custom');
        const expires = Number(new URL(response.url()).searchParams.get('expires'));
        const clock = options.php ? Date.parse(provenance.clock) : Date.now();
        assert.ok(Math.abs(expires - clock / 1000 - 180) <= 5, 'configured upload URL lifetime');
        for (const expired of cleanup.expired) {
          await assert.rejects(stat(expired), { code: 'ENOENT' });
        }
        assert.ok((await stat(cleanup.recent)).isFile());
      } else if ('previewUpload' in step) {
        const signed = await page.evaluate(() => window.Livewire.first().preview());
        const url = new URL(signed, base);
        assert.equal(url.origin, base.origin);
        const provider = step.previewUpload === "provider" && !options.php;
        if (provider) {
          const redirect = await page.request.get(url.href, { maxRedirects: 0 });
          assert.equal(redirect.status(), 307);
          assert.equal(redirect.headers()['cache-control'], 'private, no-store');
          const location = new URL(redirect.headers().location);
          assert.equal(location.origin, base.origin);
          assert.match(location.pathname, /^\/fixture-private\/fixture-tmp\/[a-zA-Z0-9]{40}$/);
          assert.ok(Number(location.searchParams.get('expires')) <= Number(url.searchParams.get('expires')));
          const guest = await browser.newContext();
          try {
            assert.equal((await guest.request.get(url.href, { maxRedirects: 0 })).status(), 403);
          } finally {
            await guest.close();
          }
        }
        const preview = await page.request.get(url.href);
        assert.equal(preview.status(), 200);
        assert.equal(preview.headers()['content-type'].split(';')[0], provider
          ? 'application/octet-stream' : 'image/png');
        assert.equal((await preview.body()).subarray(0, 8).toString('hex'), '89504e470d0a1a0a');
        url.searchParams.set('signature', 'bogus');
        assert.equal((await page.request.get(url.href)).status(), (options.php ? 401 : 403));
      } else if ('removeUpload' in step) {
        const uploads = await idle();
        const dispatched = uploads.flatMap(exchange => exchange.response.body.components[0].effects.dispatches ?? [])
          .findLast(event => event.name === 'upload:finished');
        assert.ok(dispatched);
        await page.evaluate(({ name, filename }) => new Promise(resolve => {
          window.Livewire.first().$removeUpload(name, filename, resolve);
        }), { name: step.removeUpload, filename: dispatched.params.tmpFilenames[0] });
      } else if ('entangle' in step) {
        await page.evaluate(() => {
          const host = document.querySelector('#client-expressions');
          const node = document.createElement('div');
          node.setAttribute('x-data', `{ value: ${host.dataset.binding} }`);
          const input = document.createElement('input');
          input.id = 'entangled';
          input.setAttribute('x-model', 'value');
          node.append(input);
          host.append(node);
        });
        const input = page.locator('#entangled');
        await page.waitForFunction(() => document.querySelector('#entangled')?.value === 'Second');
        await input.fill(step.entangle);
      } else if (step.navigatePersist) {
        await idle();
        await page.evaluate(() => { window.fixturePersisted = document.querySelector('#persisted'); });
        await page.locator('#navigate-effects').click();
        await page.waitForURL(url => url.pathname === '/page-effects-next');
        await page.waitForFunction(() => document.querySelector('h1')?.textContent === 'Next page');
        assert.equal(await page.locator('#persisted').innerText(), 'Original node');
        assert.ok(await page.evaluate(() => document.querySelector('#persisted') === window.fixturePersisted));
      } else if ('scroll' in step) {
        await page.locator(step.scroll).scrollIntoViewIfNeeded();
      } else if ('click' in step) {
        await page.locator(step.click).click();
      } else if ('invoke' in step) {
        const value = await page.evaluate(({ invoke, args = [] }) =>
          window.Livewire.first()[invoke](...args), step);
        if (Object.hasOwn(step, 'equals')) assert.deepEqual(value, step.equals);
      } else if (step.historyCacheEnabled) {
        const exchanges = await idle();
        assert.ok(!exchanges.at(-1).cacheControl?.includes('no-store'));
      } else if ('callTogether' in step) {
        await page.evaluate(calls => Promise.all(calls.map(({ component, method, args = [] }) =>
          window.Livewire.getByName(component)[0][method](...args)
        )), step.callTogether);
      } else if (step.idle === true) {
        await idle(step.updates);
      } else if ('dispatchEvent' in step) {
        await page.evaluate(({ component, dispatchEvent, payload = {} }) =>
          window.Livewire.getByName(component)[0].$dispatchSelf(dispatchEvent, payload), step);
      } else if ('broadcast' in step) {
        await page.evaluate(({ broadcast, payload }) => window.fixtureBroadcast(broadcast, payload), step);
      } else if ('requestError' in step) {
        await page.evaluate(() => window.Livewire.interceptRequest(({ onError }) => {
          onError(({ preventDefault }) => preventDefault());
        }));
        const received = page.waitForResponse(response => response.request().method() === 'POST'
          && 'x-livewire' in response.request().headers());
        await page.locator(step.requestError).click();
        assert.equal((await received).status(), step.status);
      } else if ('rejectedAction' in step) {
        const rejected = await page.evaluate(async ({ rejectedAction, args = [] }) => {
          try {
            await window.Livewire.first()[rejectedAction](...args);
          } catch ({ status, errors }) {
            return { status, errors };
          }
        }, step);
        assert.deepEqual(rejected, step.equals);
      } else if ('css' in step) {
        await page.waitForFunction(({ css, property, equals }) => {
          const el = document.querySelector(css);
          return el && getComputedStyle(el).getPropertyValue(property) === equals;
        }, step);
      } else if ('modulePreload' in step) {
        const hrefs = await page.locator('head link[rel="modulepreload"]').evaluateAll(els => els.map(el => el.href));
        assert.ok(hrefs.some(href => new URL(href).pathname.endsWith('/' + step.modulePreload)));
        const asset = hrefs.find(href => new URL(href).pathname.endsWith('/' + step.modulePreload));
        assert.equal((await page.request.get(asset)).status(), 200);
        const unknown = new URL(asset);
        unknown.pathname = unknown.pathname.replace(step.modulePreload, 'missing-module.js');
        assert.equal((await page.request.get(unknown.href)).status(), 404);
        unknown.pathname = unknown.pathname.replace('missing-module.js', 'test%2Fsecret.js');
        assert.equal((await page.request.get(unknown.href)).status(), 404);
      } else if ('title' in step) {
        assert.equal(await page.title(), step.title);
      } else if ('error' in step) {
        try {
          await page.waitForFunction(({ field, value }) =>
            window.Livewire.first().$errors.first(field) === value, { field: step.error, value: step.equals });
        } catch (error) {
          const actual = await page.evaluate(field => window.Livewire.first().$errors.first(field), step.error);
          throw new Error(`${scenario.id} (${bundle}): expected error on ${step.error} to be ${JSON.stringify(step.equals)}, saw ${JSON.stringify(actual)}`, { cause: error });
        }
      } else if ('query' in step) {
        await page.waitForFunction(({ key, value }) =>
          new URL(location.href).searchParams.get(key) === value, { key: step.query, value: step.equals });
      } else if ('absent' in step) {
        await page.locator(step.absent).waitFor({ state: 'detached' });
      } else if ('text' in step) {
        // Wait for the DOM morph, not only for the HTTP exchange to finish.
        try {
          await page.waitForFunction(({ selector, value }) =>
            document.querySelector(selector)?.textContent === value, { selector: step.text, value: step.equals });
        } catch (error) {
          const actual = await page.locator(step.text).allTextContents();
          throw new Error(`${scenario.id} (${bundle}): expected ${step.text} to show ${JSON.stringify(step.equals)}, saw ${JSON.stringify(actual)}`, { cause: error });
        }
      } else {
        throw new Error(`unknown scenario step: ${JSON.stringify(step)}`);
      }
    }
    const exchanges = await idle();
    assert.ok(exchanges.length > 0, 'case did not generate any updates');
    const boundaries = scenario.responseBoundaries
      ? await assertResponseBoundaries(page, exchanges.at(-1), { base, path: scenario.path, php: options.php })
      : scenario.actionModelBoundaries
        ? await assertActionModelBoundaries(page, exchanges.find(exchange =>
          exchange.request.body.components[0].calls[0]?.method === 'select'
          && exchange.response.status === 200), { base, scenario, bundle, php: options.php })
        : undefined;
    if (scenario.mountRedirect) {
      const [from, to] = scenario.mountRedirect;
      const response = await page.request.get(new URL(from, base).href, { maxRedirects: 0 });
      assert.equal(response.status(), 302);
      assert.equal(new URL(response.headers().location, base).href, new URL(to, base).href);
    }
    if (scenario.largeAction) {
      // Verify the stock JS can fingerprint and send a 300 KiB argument without
      // embedding that argument in the committed recording.
      const bytes = 300 * 1024;
      const result = await page.evaluate(({ action, bytes }) =>
        window.Livewire.first()[action]('x'.repeat(bytes)), { action: scenario.largeAction, bytes });
      assert.equal(result, bytes);
      await idle(exchanges.length + 1);
      const rejected = await page.evaluate(({ action, bytes }) => new Promise(resolve => {
        window.Livewire.interceptRequest(({ onError }) => {
          onError(({ response, preventDefault }) => {
            preventDefault();
            resolve(response.status);
          });
        });
        Promise.resolve(window.Livewire.first()[action]('x'.repeat(bytes))).catch(() => {});
      }), { action: scenario.largeAction, bytes: scenario.negative.maxBodyBytes + 1 });
      assert.equal(rejected, options.php ? 500 : 413);
      await idle(exchanges.length + 1);
      const recovered = await page.evaluate(action => window.Livewire.first()[action]('ok'), scenario.largeAction);
      assert.equal(recovered, 2, 'the unchanged client can send a valid update after rejection');
      await idle(exchanges.length + 2);
    }
    if (scenario.customUpdate) {
      const [exchange] = exchanges;
      assert.equal(new URL(exchange.url).pathname, scenario.customUpdate);
      const data = structuredClone(exchange.request.body);
      data.components[0].snapshot = exchange.response.body.components[0].snapshot;
      data.components[0].calls = [];
      const url = exchange.url;
      const headers = { 'content-type': 'application/json', 'x-livewire': '' };
      const accepted = await page.request.post(url, {
        headers: { ...headers, 'content-type': 'application/vnd.fixture+json' }, data, maxRedirects: 0,
      });
      assert.equal(accepted.status(), 200, 'JSON media type suffix');
      assert.equal(accepted.headers()['x-fixture-update-route'], 'custom');
      const old = options.php ? await (await page.request.get(new URL('/fixture/default-update', base).href)).text() : '/oxwire/update';
      for (const [prefix, requestHeaders, expected] of [
        [old, headers, 404],
        [url, { 'content-type': 'application/json' }, 404],
        [url, { ...headers, 'content-type': 'text/plain', 'x-csrf-token': data._token }, 404],
      ]) {
        const denied = await page.request.post(new URL(prefix, base).href, { headers: requestHeaders, data, maxRedirects: 0 });
        assert.equal(denied.status(), expected, `route guard: ${prefix} (${Object.keys(requestHeaders)})`);
      }
      const expired = await page.request.post(url, {
        headers, data: { ...data, _token: 'invalid' }, maxRedirects: 0,
      });
      assert.equal(expired.status(), 419, 'custom update keeps CSRF protection');
    }
    return {
      assetSha384,
      initial: markup,
      boundaries,
      updates: exchanges.map(({ request, response }) => {
        assert.equal(typeof request.body._token, 'string', 'browser update did not send a CSRF token');
        return { request: { ...request, body: { ...request.body, _token: '<session>' } }, response };
      }),
    };
  });

  const negative = {};
  if (scenario.negative) {
    for (const name of scenario.negative.checks) {
      negative[name] = await fixturePage(bundle, async ({ page, idle }) => {
        if (scenario.negative.trigger) await page.locator(scenario.negative.trigger).click();
        const [exchange] = await idle(1);
        assert.equal(new URL(exchange.url).origin, base.origin, 'invalid-input check must remain on the fixture origin');
        if (name === 'lazy-checksum') {
          const payload = structuredClone(exchange.request.body);
          const [component] = payload.components;
          const [call] = component.calls;
          assert.equal(call.method, '__lazyLoad');
          const text = Buffer.from(call.params[0], 'base64').toString('utf8');
          const altered = text.replace(/[0-9a-f](?="}$|$)/, last => last === '0' ? '1' : '0');
          assert.notEqual(altered, text, 'lazy container has a trailing checksum');
          call.params[0] = Buffer.from(altered).toString('base64');
          return negativeResult(name, await post(page, exchange, JSON.stringify(payload)), options);
        }
        const payload = structuredClone(exchange.request.body);
        const first = payload.components[0];
        first.snapshot = exchange.response.body.components[0].snapshot;
        first.updates = {};
        first.calls = [];
        const control = await post(page, exchange, JSON.stringify(payload), true);
        assert.equal(control.status, 200, `${name}: valid control request was rejected`);
        const fresh = { request: exchange.request, response: { body: control.json } };
        const result = await post(page, exchange, invalidBody(name, scenario.negative, fresh), name === 'missing-json-argument');
        return negativeResult(name, result, options);
      });
    }
  }
  return { ...positive, negative };
}

async function seedUploadCleanup(bundle) {
  const root = process.env.OXWIRE_TEST_UPLOAD_STORAGE;
  // Also allow manual recording against a preconfigured external fixture.
  assert.ok(root, 'use the native backend recorder for the upload config case');
  const dir = options.php ? join(root, 'fixture-tmp') : join(root, bundle, 'fixture-tmp');
  await mkdir(dir, { recursive: true });
  const expired = ['E'.repeat(40), 'E'.repeat(40) + '.json'].map(name => join(dir, name));
  const recent = join(dir, 'R'.repeat(40));
  for (const path of expired) {
    await writeFile(path, 'old');
    await utimes(path, 1_000_000_000, 1_000_000_000);
  }
  await writeFile(recent, 'keep');
  return { expired, recent };
}


function post(page, exchange, body, readJson = false) {
  return page.evaluate(async ({ url, headers, body, readJson }) => {
    const response = await fetch(url, { method: 'POST', headers, body, redirect: 'error' });
    return { status: response.status, json: readJson && response.ok ? await response.json() : null };
  }, { url: exchange.url, headers: exchange.request.headers, body, readJson });
}
