import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { cp, mkdir, mkdtemp, readdir, readFile, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

const exec = promisify(execFile);
const [consoleBinary] = process.argv.slice(2);
assert.ok(consoleBinary, 'usage: console.mjs RUST_CONSOLE_BINARY');
const binary = resolve(consoleBinary);
const oracle = fileURLToPath(new URL('../php', import.meta.url));
const root = await mkdtemp(join(tmpdir(), 'oxwire-console-parity-'));
const phpDir = join(root, 'php');
const rustDir = join(root, 'rust');

async function files(dir) {
  const names = await readdir(dir, { recursive: true, withFileTypes: true });
  return names.filter(entry => entry.isFile()).map(entry => join(entry.parentPath, entry.name));
}

try {
  await mkdir(rustDir);
  await cp(oracle, phpDir, {
    recursive: true,
    filter: path => !['vendor', '.env'].includes(basename(path)),
  });
  await symlink(join(oracle, 'vendor'), join(phpDir, 'vendor'), 'dir');

  const php = (...args) => exec(process.env.PHP_BIN || 'php', ['artisan', ...args, '--no-interaction'], { cwd: phpDir });
  const rust = (...args) => exec(binary, args, { cwd: rustDir });
  const name = 'conformance-card';
  await php('livewire:stubs');
  await rust('oxwire:stubs');
  await php('livewire:layout');
  await rust('oxwire:layout');
  await php('livewire:form', 'ConformanceForm');
  await rust('oxwire:form', 'conformance-form');
  await php('make:livewire', name, '--mfc', '--test', '--emoji=false');
  await rust('oxwire:make', name);

  const observed = (all, patterns) => patterns.map(pattern => all.some(file => pattern.test(file)));
  const phpPaths = [
    /\/stubs\/livewire\.view\.stub$/,
    /\/layouts\/app\.blade\.php$/,
    /\/ConformanceForm\.php$/,
    /\/conformance-card\/conformance-card\.php$/,
    /\/conformance-card\/conformance-card\.blade\.php$/,
    /\/conformance-card\/conformance-card\.test\.php$/,
  ];
  const rustPaths = [
    /\/stubs\/oxwire\/view\.blade\.html$/,
    /\/layouts\/app\.blade\.html$/,
    /\/forms\/conformance_form\.rs$/,
    /\/src\/components\/conformance_card\.rs$/,
    /\/oxwire\/conformance-card\.blade\.html$/,
    /\/tests\/conformance_card\.rs$/,
  ];
  const original = observed(await files(phpDir), phpPaths);
  assert.deepEqual(original, Array(6).fill(true));
  assert.deepEqual(observed(await files(rustDir), rustPaths), original);
  await php('livewire:convert', name, '--sfc');
  await rust('oxwire:convert', name, '--to', 'inline');
  const inlinePhp = await files(phpDir);
  const inlineRust = await files(rustDir);
  assert.ok(inlinePhp.some(file => file.endsWith('/conformance-card.blade.php')));
  assert.ok(!inlinePhp.some(file => phpPaths[3].test(file)));
  assert.ok(!inlineRust.some(file => rustPaths[4].test(file)));
  const component = inlineRust.find(file => rustPaths[3].test(file));
  assert.match(await readFile(component, 'utf8'), /template = "/);
  await php('livewire:convert', name, '--mfc');
  await rust('oxwire:convert', name, '--to', 'separate');
  assert.deepEqual(observed(await files(phpDir), phpPaths), original);
  assert.deepEqual(observed(await files(rustDir), rustPaths), original);
  console.log('console: scaffold artifacts and conversion round trips match');
} finally {
  await rm(root, { force: true, recursive: true });
}
