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
  const paths = async dir => (await files(dir)).map(file => file.slice(dir.length + 1));
  const assertPaths = async (dir, { present = [], absent = [] }) => {
    const actual = await paths(dir);
    for (const suffix of present) assert.ok(actual.some(file => file.endsWith(suffix)), `missing ${suffix}`);
    for (const suffix of absent) assert.ok(!actual.some(file => file.endsWith(suffix)), `unexpected ${suffix}`);
  };

  await php('livewire:stubs');
  await rust('oxwire:stubs');
  await php('livewire:layout');
  await rust('oxwire:layout');
  await php('livewire:form', 'ConformanceForm');
  await rust('oxwire:form', 'conformance-form');
  await assertPaths(phpDir, { present: ['stubs/livewire.view.stub', 'layouts/app.blade.php', 'ConformanceForm.php'] });
  await assertPaths(rustDir, { present: ['stubs/oxwire/view.blade.html', 'layouts/app.blade.html', 'forms/conformance_form.rs'] });

  const defaultName = 'default-card';
  await php('make:livewire', defaultName);
  await rust('oxwire:make', defaultName);
  for (const [dir, extension] of [[phpDir, 'php'], [rustDir, 'html']]) {
    const generated = (await paths(dir)).filter(file => /(?:default-card|default_card|DefaultCard)/.test(file));
    assert.deepEqual(generated.map(file => basename(file)), [`⚡default-card.blade.${extension}`]);
  }

  const name = 'conformance-card';
  await php('make:livewire', name, '--mfc', '--test', '--js', '--css', '--emoji=false');
  await rust('oxwire:make', name, '--mfc', '--test', '--js', '--css', '--emoji=false');
  const multiPhp = ['php', 'blade.php', 'test.php', 'js', 'css'].map(ext => `${name}/${name}.${ext}`);
  const multiRust = ['blade.html', 'js', 'css'].map(ext => `${name}/${name}.${ext}`);
  await assertPaths(phpDir, { present: multiPhp });
  await assertPaths(rustDir, { present: [...multiRust, 'tests/conformance_card.rs'] });

  await php('livewire:convert', name, '--sfc');
  await rust('oxwire:convert', name, '--sfc');
  const phpSingle = `resources/views/components/${name}.blade.php`;
  const rustSingle = `resources/views/components/${name}.blade.html`;
  await assertPaths(phpDir, { present: [phpSingle], absent: multiPhp });
  await assertPaths(rustDir, { present: [rustSingle, 'tests/conformance_card.rs'], absent: multiRust });
  for (const [dir, single] of [[phpDir, phpSingle], [rustDir, rustSingle]]) {
    const source = await readFile(join(dir, single), 'utf8');
    assert.match(source, /<script>/);
    assert.match(source, /<style>/);
  }

  await php('livewire:convert', name, '--mfc');
  await rust('oxwire:convert', name, '--mfc');
  await assertPaths(phpDir, { present: multiPhp, absent: [phpSingle] });
  await assertPaths(rustDir, { present: [...multiRust, 'tests/conformance_card.rs'], absent: [rustSingle] });

  const className = 'native-card';
  const component = 'src/components/native_card.rs';
  const template = 'resources/views/livewire/native-card.blade.html';
  const test = 'tests/native_card.rs';
  await rust('oxwire:make', className, '--class', '--test');
  await assertPaths(rustDir, { present: [component, template, test] });
  const originalView = await readFile(join(rustDir, template), 'utf8');
  await rust('oxwire:convert', className, '--to', 'inline');
  await assertPaths(rustDir, { present: [component, test], absent: [template] });
  assert.match(await readFile(join(rustDir, component), 'utf8'), /template = "/);
  await rust('oxwire:convert', className, '--to', 'separate');
  await assertPaths(rustDir, { present: [component, template, test] });
  assert.equal(await readFile(join(rustDir, template), 'utf8'), originalView);
  console.log('console: scaffold artifacts and conversion round trips match');
} finally {
  await rm(root, { force: true, recursive: true });
}
