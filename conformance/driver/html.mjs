import assert from 'node:assert/strict';
import { parse, parseFragment } from 'parse5';

export function* elements(node) {
  if (node.tagName) yield node;
  for (const child of node.childNodes ?? []) yield* elements(child);
  if (node.content) yield* elements(node.content);
}

export function attrs(node) {
  return Object.fromEntries((node.attrs ?? []).map(({ name, value }) => [name, value]));
}

// Use the parser for locations only. Reserializing a DOM would hide changes in
// quoting, escaping, indentation and morph comments.
export function initialMarkup(html, id) {
  const regions = [...elements(parse(html, { sourceCodeLocationInfo: true }))]
    .filter(node => attrs(node)['data-oxwire-case'] === id);
  assert.equal(regions.length, 1, `expected one data-oxwire-case="${id}" region`);
  const { startTag, endTag } = regions[0].sourceCodeLocation;
  assert.ok(endTag, 'fixture region must have an explicit closing tag');
  return html.slice(startTag.endOffset, endTag.startOffset);
}

export function protocolMarkup(html) {
  const spans = [];
  const components = [];
  for (const node of elements(parseFragment(html, { sourceCodeLocationInfo: true }))) {
    const attributes = attrs(node);
    const id = attributes['wire:id'];
    const snapshot = attributes['wire:snapshot'];
    const effects = attributes['wire:effects'];
    if (id !== undefined || snapshot !== undefined || effects !== undefined) {
      assert.ok(id, 'protocol attributes without wire:id');
      if (snapshot !== undefined) assert.equal(JSON.parse(snapshot).memo.id, id, 'snapshot id disagrees with wire:id');
      components.push({
        id,
        ...(snapshot === undefined ? {} : { snapshot: JSON.parse(snapshot) }),
        ...(effects === undefined ? {} : { effects: JSON.parse(effects) }),
      });
    }
    const startTag = node.sourceCodeLocation?.startTag;
    for (const name of ['wire:id', 'wire:snapshot', 'wire:effects']) {
      const location = startTag?.attrs?.[name];
      if (!location) continue;
      let start = location.startOffset;
      // The preceding separator belongs to the removed attribute.
      while (/[ \t\r\n\f]/.test(html[start - 1] ?? '')) start--;
      spans.push([start, location.endOffset]);
    }
  }
  let cursor = 0;
  let stripped = '';
  for (const [start, end] of spans.sort((a, b) => a[0] - b[0])) {
    stripped += html.slice(cursor, start);
    cursor = end;
  }
  return { html: stripped + html.slice(cursor), components };
}
