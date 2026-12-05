import assert from 'node:assert/strict';
import { spawn, execFile } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const exec = promisify(execFile);
const [phpOutput, rustOutput, counter, consoleBinary] = process.argv.slice(2);
assert.ok(phpOutput && rustOutput && counter, 'usage: record-s3.mjs PHP_JSON RUST_JSON COUNTER_BINARY');
assert.ok(process.env.MINIO_BIN, 'MINIO_BIN must be a native MinIO binary');

const data = await mkdtemp(join(tmpdir(), 'oxwire-minio-'));
const user = 'fixture' + randomBytes(8).toString('hex');
const password = randomBytes(24).toString('hex');
const bucket = 'oxwire-fixture';

const reserve = createServer();
reserve.listen(0, '127.0.0.1');
await once(reserve, 'listening');
const port = reserve.address().port;
await promisify(reserve.close).call(reserve);
const endpoint = 'http://127.0.0.1:' + port;
const env = {
  ...process.env,
  OXWIRE_FIXTURE_S3_ENDPOINT: endpoint,
  OXWIRE_FIXTURE_S3_BUCKET: bucket,
  OXWIRE_FIXTURE_S3_KEY: user,
  OXWIRE_FIXTURE_S3_SECRET: password,
};
const server = spawn(process.env.MINIO_BIN, ['server', '--address', '127.0.0.1:' + port, data], {
  env: { ...process.env, MINIO_ROOT_USER: user, MINIO_ROOT_PASSWORD: password, MINIO_BROWSER: 'off', MINIO_API_CORS_ALLOW_ORIGIN: '*' },
  stdio: 'ignore',
});
const closed = once(server, 'close');
closed.catch(() => {});
try {
  const deadline = Date.now() + 15_000;
  do {
    const ready = await fetch(endpoint + '/minio/health/ready').then(response => response.ok, () => false);
    if (ready) break;
    assert.ok(Date.now() < deadline && server.exitCode === null, 'MinIO did not start');
    await delay(50);
  } while (true);

  const signedCurl = async (...args) => {
    try {
      return (await exec('curl', [
        '--silent', '--fail', '--aws-sigv4', 'aws:amz:us-east-1:s3',
        '--user', user + ':' + password, ...args,
      ])).stdout;
    } catch (error) {
      // Do not log curl's reconstructed command, which contains test credentials.
      throw new Error('MinIO bucket operation failed (' + error.code + ')');
    }
  };
  await signedCurl('--request', 'PUT', endpoint + '/' + bucket);
  if (consoleBinary) {
    const policy = '<?xml version="1.0" encoding="UTF-8"?><LifecycleConfiguration xmlns="http://s3.amazonaws.com/doc/2006-03-01/"><Rule><ID>unrelated</ID><Filter><Prefix>other/</Prefix></Filter><Status>Enabled</Status><Expiration><Days>7</Days></Expiration></Rule></LifecycleConfiguration>';
    await signedCurl('--request', 'PUT', '--header', 'Content-Type: application/xml',
      '--header', 'Content-MD5: ' + createHash('md5').update(policy).digest('base64'),
      '--data-binary', policy, endpoint + '/' + bucket + '?lifecycle');
    await exec(resolve(consoleBinary), ['oxwire:configure-s3-upload-cleanup'], { env, cwd: data });
    const first = await signedCurl(endpoint + '/' + bucket + '?lifecycle');
    assert.match(first, /<Prefix>oxwire-tmp\/<\/Prefix>/);
    assert.match(first, /<Days>1<\/Days>/);
    assert.match(first, /<ID>unrelated<\/ID>/);
    assert.match(first, /<Days>7<\/Days>/);
    await exec(resolve(consoleBinary), ['oxwire:configure-s3-upload-cleanup'], { env, cwd: data });
    assert.equal(await signedCurl(endpoint + '/' + bucket + '?lifecycle'), first);
  }
  for (const [script, args] of [
    ['record-php.mjs', [phpOutput, 'uploads-s3']],
    ['record-rust.mjs', [rustOutput, counter, 'uploads-s3']],
  ]) {
    const child = spawn(process.execPath, [fileURLToPath(new URL(script, import.meta.url)), ...args], {
      env,
      stdio: 'inherit',
    });
    const [code] = await once(child, 'close');
    assert.equal(code, 0, script + ' passed');
  }
  const compare = spawn(process.execPath, [
    fileURLToPath(new URL('compare.mjs', import.meta.url)), phpOutput, rustOutput,
  ], { stdio: 'inherit', env });
  assert.equal((await once(compare, 'close'))[0], 0);
} finally {
  server.kill();
  await closed.catch(() => {});
  await rm(data, { recursive: true, force: true });
}
