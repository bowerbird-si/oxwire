import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const [out, caseId = 'counter'] = process.argv.slice(2);
if (!out || process.argv.length > 4) throw new Error('usage: record-php.mjs OUTPUT [CASE]');
const port = process.env.OXWIRE_ORACLE_PORT ?? '19813';
if (!/^\d+$/.test(port) || Number(port) > 65535) throw new Error('invalid OXWIRE_ORACLE_PORT');
const sessionDir = await mkdtemp(join(tmpdir(), 'oxwire-oracle-'));
const oracle = spawn(process.env.PHP_BIN || 'php', [
  '-S', `127.0.0.1:${port}`, '-t', 'public', 'public/index.php',
], {
  cwd: new URL('../php/', import.meta.url),
  env: { ...process.env, OXWIRE_ORACLE_SESSION_DIR: sessionDir, OXWIRE_ORACLE_CASE: caseId },
  stdio: ['ignore', 'ignore', 'pipe'],
});
let log = '';
const oracleExit = once(oracle, 'close');
try {
  const origin = await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error('oracle did not start')), 10_000);
    oracleExit.then(([code]) => {
      clearTimeout(timeout);
      reject(new Error(`PHP oracle exited (${code})`));
    }, error => {
      clearTimeout(timeout);
      reject(error);
    });
    oracle.stderr.setEncoding('utf8').on('data', chunk => {
      log = (log + chunk).slice(-16_384);
      const address = log.match(/Development Server \(http:\/\/127\.0\.0\.1:(\d+)\) started/);
      if (address) {
        clearTimeout(timeout);
        resolve(`http://127.0.0.1:${address[1]}`);
      }
    });
  });
  const driver = spawn(process.execPath, [
    fileURLToPath(new URL('./record.mjs', import.meta.url)), '--base', origin, '--php',
    '--out', out, '--case', caseId,
  ], { stdio: 'inherit', env: { ...process.env, OXWIRE_TEST_UPLOAD_STORAGE: join(sessionDir, 'uploads') } });
  const [code] = await once(driver, 'exit');
  if (code !== 0) throw new Error(`recorder exited (${code})`);
} catch (error) {
  console.error(log);
  throw error;
} finally {
  oracle.kill();
  await oracleExit.catch(() => {});
  await rm(sessionDir, { recursive: true, force: true });
}
