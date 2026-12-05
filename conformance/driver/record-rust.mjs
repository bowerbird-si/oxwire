import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const [out, binary = fileURLToPath(new URL('../../target/debug/examples/counter', import.meta.url)), caseId = 'counter'] = process.argv.slice(2);
if (!out || process.argv.length > 5) throw new Error('usage: record-rust.mjs OUTPUT [COUNTER_BINARY] [CASE]');

const servers = [];
const storageDir = await mkdtemp(join(tmpdir(), 'oxwire-fixture-'));
try {
  const origins = [];
  for (const bundle of ['normal', 'csp']) {
    const server = spawn(binary, [bundle], {
      stdio: ['ignore', 'pipe', 'inherit'],
      env: { ...process.env, OXWIRE_FIXTURE_STORAGE: join(storageDir, bundle), OXWIRE_FIXTURE_CASE: caseId },
    });
    const exit = once(server, 'close');
    // Keep an early startup failure observable while the second backend starts.
    exit.catch(() => {});
    servers.push({ server, exit });
    origins.push(await new Promise((resolve, reject) => {
      const lines = createInterface({ input: server.stdout });
      const timeout = setTimeout(() => reject(new Error(`Oxwire ${bundle} backend did not start`)), 15_000);
      lines.on('line', line => {
        const match = /^OXWIRE_FIXTURE (http:\/\/127\.0\.0\.1:\d+)$/.exec(line);
        if (match) {
          clearTimeout(timeout);
          resolve(match[1]);
        }
      });
      exit.then(([code]) => {
        clearTimeout(timeout);
        reject(new Error(`Oxwire ${bundle} backend exited (${code})`));
      }, error => {
        clearTimeout(timeout);
        reject(error);
      });
    }));
  }
  const driver = spawn(process.execPath, [
    fileURLToPath(new URL('./record.mjs', import.meta.url)), '--base', origins[0],
    '--csp-base', origins[1], '--out', out, '--case', caseId,
  ], { stdio: 'inherit', env: { ...process.env, OXWIRE_TEST_UPLOAD_STORAGE: storageDir } });
  const [code] = await once(driver, 'exit');
  if (code !== 0) throw new Error(`recorder exited (${code})`);
} finally {
  for (const { server } of servers) server.kill();
  await Promise.allSettled(servers.map(({ exit }) => exit));
  await rm(storageDir, { recursive: true, force: true });
}
