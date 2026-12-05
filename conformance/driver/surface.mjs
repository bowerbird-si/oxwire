import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { parse } from 'acorn';

const files = ['livewire.min.js', 'livewire.csp.min.js'];
const out = new URL('../surface.json', import.meta.url);

const property = node => node?.computed ? node.property?.value : node?.property?.name;
const nameOf = node => node?.name ?? node?.value;
const group = key => key === 'originalEffects' ? 'effects'
  : ['memo', 'effects'].includes(key) ? key : undefined;
const ownCheck = callee => property(callee) === 'hasOwn'
  || (property(callee) === 'call' && property(callee.object) === 'hasOwnProperty');

function extract(source) {
  const visited = [];
  function walk(node, scope, parent) {
    if (!node?.type) return;
    if (node.type === 'Program' || node.type === 'BlockStatement' || /Function/.test(node.type)) {
      scope = { parent: scope, bindings: new Map(), functions: new Map() };
    }
    visited.push({ node, scope, parent });
    if (node.type === 'Literal') return;
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) for (const child of value) walk(child, scope, node);
      else if (value?.type) walk(value, scope, node);
    }
  }
  walk(parse(source, { ecmaVersion: 'latest' }), null, null);

  function kind(node, scope) {
    if (node?.type === 'ChainExpression') return kind(node.expression, scope);
    if (node?.type === 'MemberExpression') return group(property(node));
    if (node?.type === 'Identifier') {
      while (scope) {
        if (scope.bindings.has(node.name)) return scope.bindings.get(node.name);
        scope = scope.parent;
      }
    }
  }

  function bind(pattern, scope, type) {
    if (pattern?.type === 'Identifier') {
      scope.bindings.set(pattern.name, type);
    } else if (pattern?.type === 'ObjectPattern') {
      for (const pair of pattern.properties) {
        if (pair.type === 'Property') bind(pair.value, scope, group(nameOf(pair.key)));
      }
    } else if (pattern?.type === 'AssignmentPattern') {
      bind(pattern.left, scope, type);
    }
  }

  for (const { node, scope } of visited) {
    for (const param of node.params ?? []) bind(param, scope);
    if (node.type === 'VariableDeclarator') bind(node.id, scope, kind(node.init, scope));
    if (node.type === 'FunctionDeclaration' && node.id) {
      scope.parent.functions.set(node.id.name, { params: node.params, scope });
    }
  }

  // Follow local named helpers called with memo/effects (the callback APIs
  // otherwise hide several fields behind a minified argument name).
  for (let pass = 0; pass < 3; pass++) {
    for (const { node, scope } of visited) {
      if (node.type === 'VariableDeclarator' && kind(node.init, scope)) {
        bind(node.id, scope, kind(node.init, scope));
      }
      if (node.type !== 'CallExpression' || node.callee.type !== 'Identifier') continue;
      let enclosing = scope;
      while (enclosing && !enclosing.functions.has(node.callee.name)) enclosing = enclosing.parent;
      const helper = enclosing?.functions.get(node.callee.name);
      if (!helper) continue;
      for (const [index, arg] of node.arguments.entries()) {
        const type = kind(arg, scope);
        if (type) bind(helper.params[index], helper.scope, type);
      }
    }
  }

  const fields = {
    memo: new Set(), effects: new Set(), headers: new Set(),
    magicMethods: new Set(), markerFormats: new Set(),
  };
  // Find the minifier's local symbol for the wire-property registrar via the
  // public $get registration. This deliberately fails loudly if a re-pin
  // changes the code shape enough for the heuristic to need review.
  const registrars = new Set(visited.flatMap(({ node }) => (
    node.type === 'CallExpression' && node.arguments[0]?.value === '$get'
    && /FunctionExpression$/.test(node.arguments[1]?.type ?? '') && node.callee.type === 'Identifier'
  ) ? [node.callee.name] : []));
  assert.ok(registrars.size, 'could not identify the $wire registrar');

  function add(type, key) {
    // Alpine also has an internal effects array. Its array operations are not
    // names in a protocol effect object.
    if (type && typeof key === 'string' && !Object.hasOwn(Array.prototype, key)) fields[type].add(key);
  }

  for (const { node, scope, parent } of visited) {
    if (node.type === 'MemberExpression') add(kind(node.object, scope), property(node));
    if (node.type === 'CallExpression' && ownCheck(node.callee)) {
      add(kind(node.arguments[0], scope), node.arguments[1]?.value);
    }
    const pattern = node.type === 'VariableDeclarator' ? node.id
      : node.type === 'AssignmentExpression' ? node.left : null;
    if (pattern?.type === 'ObjectPattern') {
      const type = kind(node.init ?? node.right, scope);
      for (const pair of pattern.properties) add(type, nameOf(pair.key));
    }

    if (node.type !== 'Literal') continue;
    const value = node.value;
    if (typeof value === 'string') {
      if (/^X-(?:Livewire(?:-[\w-]+)?|CSRF-TOKEN|Socket-ID)$/i.test(value)
          || (parent?.type === 'Property' && parent.key === node
            && /^content-type$/i.test(value) && parent.value.value === 'application/json')) {
        fields.headers.add(value);
      }
      if (parent?.type === 'CallExpression' && parent.arguments[0] === node) {
        if (registrars.has(parent.callee.name)) fields.magicMethods.add(value);
        if (property(parent.callee) === 'call' && /^_{1,2}[\w]+$/.test(value)
            && property(parent.callee.object) === '$wire') fields.magicMethods.add(value);
      }
      if (/^\[if [A-Z]/.test(value)) fields.markerFormats.add(value);
    } else if (node.regex) {
      if (node.regex.pattern.includes('\\[if ')) fields.markerFormats.add(`/${node.regex.pattern}/${node.regex.flags}`);
      // The client rewrites memo.children inside the still-encoded snapshot.
      if (node.regex.pattern.startsWith('"children":')) fields.memo.add('children');
    }
  }

  return Object.fromEntries(Object.entries(fields).map(([field, values]) => [field, [...values].sort()]));
}

const bundles = {};
for (const file of files) {
  const source = await readFile(new URL(`../../crates/oxwire/assets/livewire/${file}`, import.meta.url), 'utf8');
  bundles[file] = extract(source);
}
const generated = JSON.stringify({ generator: 'conformance/driver/surface.mjs', bundles }, null, 2) + '\n';
if (process.argv[2] === '--check') {
  assert.equal(await readFile(out, 'utf8'), generated, 'protocol surface changed; review and regenerate surface.json');
} else {
  assert.equal(process.argv.length, 2, 'usage: surface.mjs [--check]');
  await writeFile(out, generated);
}
