use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    ops::Range,
    path::Path,
    sync::Arc,
};

use oxblade::{
    ast::DirectiveName,
    lexer::{DirectiveTable, Mode, TokenKind, lex},
    span::FileId,
};

use crate::{
    component::{ActionFuture, Props, Registration, unknown_action},
    finder::ViewKind,
};

#[derive(Default, serde::Serialize, serde::Deserialize, oxwire_macros::Wire)]
struct ViewOnly {}

impl crate::Component for ViewOnly {
    const NAME: &'static str = "view-only";

    fn __mount<'a>(&'a mut self, _: &'a mut crate::Cx, _: &'a mut Props) -> ActionFuture<'a> {
        Box::pin(async { Ok(serde_json::Value::Null) })
    }

    fn __dispatch<'a>(&'a mut self, _: &'a mut crate::Cx, _: crate::Call) -> ActionFuture<'a> {
        Box::pin(async { Err(unknown_action()) })
    }
}

pub(crate) static VIEW_ONLY: Registration = Registration::new::<ViewOnly>(&[]);

/// The view, skeleton and assets are read before publication and never change
/// during a request or layout replay.
pub(crate) struct PreparedSource {
    pub(crate) view: Arc<str>,
    pub(crate) placeholder: Option<Arc<str>>,
    pub(crate) modules: [Option<Arc<str>>; 3],
    pub(crate) behavior: &'static Registration,
    pub(crate) release_identity: String,
}

impl PreparedSource {
    pub(crate) fn load(
        path: &Path,
        root: &Path,
        identity: &str,
        kind: ViewKind,
        behavior: &'static Registration,
        limit: usize,
    ) -> Result<Self, String> {
        let load = || {
            let text = read(path, root, limit)?.ok_or("component view disappeared")?;
            let mut pieces = split(&text, kind, false)?;
            if kind == ViewKind::Multi {
                let stem = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.strip_suffix(".blade.html"))
                    .ok_or("invalid multi-file Blade view name")?;
                for (index, extension) in ["js", "css", "global.css"].into_iter().enumerate() {
                    let path = path.with_file_name(format!("{stem}.{extension}"));
                    pieces.modules[index] = match read(&path, root, limit)? {
                        Some(text) => {
                            let text = text.trim();
                            if text.is_empty() {
                                None
                            } else if index == 0 {
                                Some(javascript(text)?)
                            } else {
                                Some(text.to_owned())
                            }
                        }
                        None => None,
                    };
                }
            }
            Ok(Self {
                view: inline(identity, "view", pieces.view.trim()),
                placeholder: pieces
                    .placeholder
                    .as_deref()
                    .map(|text| inline(identity, "placeholder", text)),
                modules: pieces.modules.map(|source| source.map(Arc::from)),
                behavior,
                release_identity: release_identity(identity, kind, behavior),
            })
        };
        load().map_err(|error: String| format!("Oxwire view {identity}: {error}"))
    }
}

fn release_identity(identity: &str, kind: ViewKind, behavior: &Registration) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"oxwire-view-v1");
    hash.update([
        u8::from(kind == ViewKind::Multi),
        u8::from(std::ptr::eq(behavior, &VIEW_ONLY)),
    ]);
    hash.update((identity.len() as u64).to_le_bytes());
    hash.update(identity.as_bytes());
    hash.update(behavior.name.as_bytes());
    hex::encode(hash.finalize())
}

/// Keep separately identified inline sources distinct in Blade's prepared-source
/// cache even though the Laravel adapter enters them through one embedded view.
pub(crate) fn inline(identity: &str, part: &str, source: &str) -> Arc<str> {
    use sha2::{Digest, Sha256};
    let identity = hex::encode(Sha256::digest(identity.as_bytes()));
    Arc::from(format!("{{{{--oxwire:{part}:{identity}--}}}}{source}"))
}

fn read(path: &Path, root: &Path, limit: usize) -> Result<Option<String>, String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file()
        || !path
            .canonicalize()
            .map_err(|error| error.to_string())?
            .starts_with(root)
    {
        return Err("view or sidecar is not a regular file inside its component root".into());
    }
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut text = String::new();
    file.take((limit as u64).saturating_add(1))
        .read_to_string(&mut text)
        .map_err(|error| error.to_string())?;
    if text.len() > limit {
        return Err("view or sidecar exceeds the source byte limit".into());
    }
    Ok(Some(text))
}

struct Pieces {
    view: String,
    placeholder: Option<String>,
    modules: [Option<String>; 3],
}

pub(crate) fn split_for_conversion(source: &str) -> Result<(String, [Option<String>; 3]), String> {
    let pieces = split(source, ViewKind::Single, true)?;
    Ok((pieces.view, pieces.modules))
}

fn split(source: &str, kind: ViewKind, converting: bool) -> Result<Pieces, String> {
    let mut table = DirectiveTable::new();
    for name in [
        "placeholder",
        "endplaceholder",
        "island",
        "endisland",
        "script",
        "endscript",
        "assets",
        "endassets",
    ] {
        table.register_directive(name, false);
    }
    let tokens = lex(FileId(0), source, &table, Mode::Template).tokens;
    let opaque = tokens
        .iter()
        .filter(|token| !matches!(token.kind, TokenKind::Text | TokenKind::Directive(..)))
        .map(|token| token.span.start as usize..token.span.end as usize)
        .collect::<Vec<_>>();
    let (elements, ignored) = raw_elements(source, &opaque);
    let mut island_depth = 0usize;
    let mut blocks = Vec::new();
    let mut protected = Vec::new();
    let mut start = None;
    let mut placeholder = None;
    let mut removals = Vec::new();
    let mut ignored = ignored.iter().peekable();
    for token in tokens {
        let at = token.span.start as usize;
        while ignored.peek().is_some_and(|range| range.end <= at) {
            ignored.next();
        }
        if ignored.peek().is_some_and(|range| range.contains(&at)) {
            continue;
        }
        match token.kind {
            TokenKind::Php(_) | TokenKind::RawPhp(_) => {
                return Err("PHP is not supported in native component views".into());
            }
            TokenKind::Directive(DirectiveName::Custom(name), arguments) => match name.as_str() {
                "script" | "assets" => blocks.push((name, at)),
                "endscript" | "endassets"
                    if blocks
                        .last()
                        .is_some_and(|(open, _)| name.strip_prefix("end") == Some(open.as_str())) =>
                {
                    if let Some((_, start)) = blocks.pop() {
                        protected.push(start..token.span.end as usize);
                    }
                }
                _ if !blocks.is_empty() => {}
                "island" => island_depth += 1,
                "endisland" => island_depth = island_depth.saturating_sub(1),
                "placeholder" if island_depth == 0 => {
                    if arguments.is_some() || start.is_some() || placeholder.is_some() {
                        return Err(format!("invalid or duplicate @placeholder at byte {at}"));
                    }
                    start = Some((at, token.span.end as usize));
                }
                "endplaceholder" if island_depth == 0 => {
                    let (open, body) = start
                        .take()
                        .ok_or_else(|| format!("unmatched @endplaceholder at byte {at}"))?;
                    placeholder = Some(source[body..at].to_owned());
                    removals.push(open..token.span.end as usize);
                }
                _ => {}
            },
            _ => {}
        }
    }
    if let Some((at, _)) = start {
        return Err(format!("unclosed @placeholder at byte {at}"));
    }

    let mut modules = [None, None, None];
    if kind == ViewKind::Single {
        protected.extend(removals.iter().cloned());
        if converting {
            removals.clear();
        }
        protected.sort_unstable_by_key(|range| range.start);
        let mut end = 0;
        for range in &mut protected {
            end = end.max(range.end);
            range.end = end;
        }
        for (index, module) in modules.iter_mut().enumerate() {
            if let Some(element) = elements.iter().rev().find(|element| {
                element.kind == index && {
                    let after = protected.partition_point(|range| range.start <= element.span.start);
                    after == 0 || protected[after - 1].end <= element.span.start
                }
            }) {
                let text = source[element.body.clone()].trim();
                *module = Some(if index == 0 && !converting {
                    javascript(text)?
                } else {
                    text.to_owned()
                });
                removals.push(element.span.clone());
            }
        }
    }
    removals.sort_unstable_by_key(|range| range.start);
    let mut view = String::new();
    let mut cursor = 0;
    for range in removals {
        view.push_str(&source[cursor..range.start]);
        cursor = range.end;
    }
    view.push_str(&source[cursor..]);
    Ok(Pieces {
        view,
        placeholder,
        modules,
    })
}

struct Element {
    kind: usize,
    span: Range<usize>,
    body: Range<usize>,
}

fn raw_elements(source: &str, opaque: &[Range<usize>]) -> (Vec<Element>, Vec<Range<usize>>) {
    let mut elements = Vec::new();
    let mut ignored = Vec::new();
    let mut cursor = 0;
    let mut opaque = opaque.iter().peekable();
    while let Some(at) = source[cursor..].find('<').map(|offset| cursor + offset) {
        cursor = at + 1;
        while opaque.peek().is_some_and(|range| range.end <= at) {
            opaque.next();
        }
        if let Some(range) = opaque.peek().filter(|range| range.contains(&at)) {
            cursor = range.end;
            continue;
        }
        let tail = &source[at..];
        if tail.starts_with("<!--") {
            cursor = tail.find("-->").map_or(source.len(), |end| at + end + 3);
            ignored.push(at..cursor);
            continue;
        }
        let Some(first) = tail.as_bytes().get(1) else {
            break;
        };
        if !first.is_ascii_alphabetic() && *first != b'/' {
            continue;
        }
        let name_end = tail[1..]
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || b"-_:".contains(byte))
            .count()
            + 1;
        let name = &tail[1..name_end];
        let Some(end) = tag_end(&tail[name_end..]) else {
            continue;
        };
        let body = at + name_end + end + 1;
        cursor = body;
        let lower_name = name.to_ascii_lowercase();
        if !matches!(lower_name.as_str(), "script" | "style" | "textarea" | "title") {
            ignored.push(at..body);
            continue;
        }
        let search = &source[body..];
        let close = format!("</{lower_name}>");
        let Some(end) = search
            .as_bytes()
            .windows(close.len())
            .position(|bytes| bytes.eq_ignore_ascii_case(close.as_bytes()))
        else {
            ignored.push(at..source.len());
            break;
        };
        cursor = body + end + close.len();
        ignored.push(at..cursor);
        if (at == 0 || source.as_bytes()[at - 1] == b'\n')
            && matches!(name, "script" | "style")
            && source[body + end..cursor] == close
        {
            let attrs = &source[at + name_end..body - 1];
            let kind = if name == "script" {
                0
            } else if attrs
                .split_ascii_whitespace()
                .any(|part| part == "global" || part.starts_with("global="))
            {
                2
            } else {
                1
            };
            elements.push(Element {
                kind,
                span: at..cursor,
                body: body..body + end,
            });
        }
    }
    (elements, ignored)
}

fn tag_end(tail: &str) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in tail.bytes().enumerate() {
        match (quote, byte) {
            (Some(current), _) if byte == current => quote = None,
            (None, b'\'' | b'"') => quote = Some(byte),
            (None, b'>') => return Some(index),
            _ => {}
        }
    }
    None
}

fn javascript(text: &str) -> Result<String, String> {
    crate::script_module::wrap_component_script(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_excludes_island_and_literal_placeholders_and_preserves_asset_blocks() -> Result<(), String> {
        let source = r#"<main>
@island('preview')
@placeholder <i>island</i> @endplaceholder
@endisland
@verbatim
@placeholder <i>verbatim</i> @endplaceholder
<script>keep literal</script>
@endverbatim
{{-- @placeholder never @endplaceholder --}}
<!-- @placeholder never @endplaceholder -->
@script
<script>keep registered script</script>
@endscript
@assets
<script>keep registered asset</script>
@endassets
    <script>keep indented script</script>
</main>
@placeholder <div>component skeleton</div> @endplaceholder
<script>import x from 'x';
console.log(x);</script>
<style>.local { color: red }</style>
<style global>.global { color: red }</style>
"#;
        let pieces = split(source, ViewKind::Single, false)?;
        assert_eq!(
            pieces.placeholder.as_deref().map(str::trim),
            Some("<div>component skeleton</div>")
        );
        assert!(!pieces.view.contains("component skeleton"));
        for preserved in [
            "island</i>",
            "verbatim</i>",
            "keep literal",
            "keep registered script",
            "keep registered asset",
            "keep indented script",
        ] {
            assert!(pieces.view.contains(preserved), "missing {preserved}");
        }
        assert!(!pieces.view.contains("console.log"));
        assert!(
            pieces.modules[0]
                .as_deref()
                .is_some_and(|module| module.starts_with("import x from 'x';\n\nexport function"))
        );
        assert_eq!(pieces.modules[1].as_deref(), Some(".local { color: red }"));
        assert_eq!(pieces.modules[2].as_deref(), Some(".global { color: red }"));
        let multi = split(source, ViewKind::Multi, false)?;
        assert_eq!(multi.modules, [None, None, None]);
        assert!(multi.view.contains("console.log"));
        Ok(())
    }

    #[test]
    fn duplicate_unclosed_and_php_sources_are_rejected() {
        for malformed in [
            "<main></main>\n@placeholder x @endplaceholder @placeholder y @endplaceholder",
            "<main></main>\n@placeholder x",
            "<?php echo 'not a native component'; ?><main></main>",
            "<main></main>\n<script>export function boot() {}</script>",
            "<main></main>\n<script>export { boot };</script>",
            "<main></main>\n<script>/* license */ export const x = 1;</script>",
            "<main></main>\n<script>setup(); export {};</script>",
            "<main></main>\n<script>export\n{};</script>",
            "<main></main>\n<script>export\r\n{};</script>",
            "<main></main>\n<script>const n = {} / 2; export {};</script>",
            "<main></main>\n<script>// comment\u{2028}export {};</script>",
        ] {
            assert!(split(malformed, ViewKind::Single, false).is_err(), "{malformed}");
        }
    }

    #[test]
    fn component_script_handles_hoisting_regex_templates_and_comments() -> Result<(), String> {
        let source = "<main></main>\n<script>\r\n\
            /* license */ import x from './x.js'; $wire.on('ready', x);\r\n\
            import\ty from './y.js';\r\n\
            import\u{00A0}nbsp from './nbsp.js';\r\n\
            import { a as \\u0061 } from './esc.js';\r\n\
            import from from './from.js';\r\n\
            import cfg from './cfg.json' with { type: 'json' };\r\n\
            const n = {} / 2;\r\n\
            if (n > 0) { run(); } /\\{/.test('x');\r\n\
            const openingBrace = /\\{/;\r\n\
            import afterRegex from './after-regex.js';\r\n\
            const nested = `outer ${`inner\r\nexport default fake;\r\n`} tail`;\r\n\
            const prop = obj.export + obj?.export;\r\n\
            const exportData = () => import('./lazy.js');\r\n\
            const meta = import.meta.url;\r\n\
            exportData(y, nbsp, a, from, cfg, afterRegex, openingBrace, nested, prop, meta);\r\n\
            </script>";
        let pieces = split(source, ViewKind::Single, false)?;
        let module = pieces.modules[0].as_deref().ok_or("missing module")?;
        let (head, body) = module
            .split_once("\n\nexport function run($wire, $js) {")
            .ok_or("missing run wrapper")?;
        assert!(head.contains("import x from './x.js';"), "{head}");
        assert!(head.contains("import\ty from './y.js';"), "{head}");
        assert!(head.contains("import\u{00A0}nbsp from './nbsp.js';"), "{head}");
        assert!(
            head.contains("import { a as \\u0061 } from './esc.js';"),
            "{head}"
        );
        assert!(head.contains("import from from './from.js';"), "{head}");
        assert!(
            head.contains("import cfg from './cfg.json' with { type: 'json' };"),
            "{head}"
        );
        assert!(
            head.contains("import afterRegex from './after-regex.js';"),
            "{head}"
        );
        assert!(
            !head.contains("$wire.on"),
            "statement after import must stay in run(): {head}"
        );
        assert!(body.contains("$wire.on('ready', x);"), "{body}");
        assert!(
            body.contains("const exportData = () => import('./lazy.js');"),
            "{body}"
        );
        assert!(body.contains("const meta = import.meta.url;"), "{body}");

        let asi = split(
            "<main></main>\n<script>setup()\nimport './dep.js';\n(init)()</script>",
            ViewKind::Single,
            false,
        )?;
        let asi_mod = asi.modules[0].as_deref().ok_or("missing asi module")?;
        let (asi_head, asi_body) = asi_mod
            .split_once("\n\nexport function run($wire, $js) {")
            .ok_or("missing asi wrapper")?;
        assert_eq!(asi_head, "import './dep.js';");
        assert!(asi_body.contains("setup()\n;\n(init)()"), "{asi_body}");

        // Function expression division, nested function expressions, `async`/`of`
        // as identifiers, object-scoped ternaries, property keys, `for`-header `of`,
        // and labeled blocks before regexes.
        let fn_div = split(
            "<main></main>\n<script>\
            const async = 4; const a = async / 2; import './dep-async.js';\n\
            const of = 4; const b = of / 2; import './dep-of.js';\n\
            for (let n = of / 2; n; n--) {} import './dep-for-div.js';\n\
            for (const x of /export/.exec('export') || []) {}\n\
            for (const of of /[)]export/.source) {}\n\
            for (const { a: k } of [{ a: /[)]export/.source }]) { console.log(k); }\n\
            const n = function (f = function () {}) {} / 2; import './dep-fn.js';\n\
            const m = function (x = {class: 1}) {} / 2; import './dep-obj-key.js';\n\
            const o = {x: ok ? 1 : 2}; ready: {} /export/.test('x');\n\
            </script>",
            ViewKind::Single,
            false,
        )?;
        let fn_div_mod = fn_div.modules[0].as_deref().ok_or("missing fn_div module")?;
        let (fn_head, fn_body) = fn_div_mod
            .split_once("\n\nexport function run($wire, $js) {")
            .ok_or("missing fn_div wrapper")?;
        assert!(fn_head.contains("import './dep-async.js';"), "{fn_head}");
        assert!(fn_head.contains("import './dep-of.js';"), "{fn_head}");
        assert!(fn_head.contains("import './dep-for-div.js';"), "{fn_head}");
        assert!(fn_head.contains("import './dep-fn.js';"), "{fn_head}");
        assert!(fn_head.contains("import './dep-obj-key.js';"), "{fn_head}");
        assert!(fn_body.contains("ready: {} /export/.test('x');"), "{fn_body}");
        assert!(
            split(
                "<main></main>\n<script>const x = ok ? { c: 1 } : {} / 2; export {};</script>",
                ViewKind::Single,
                false,
            )
            .is_err()
        );
        Ok(())
    }
}
