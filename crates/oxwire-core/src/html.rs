use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::{Effects, Error};

/// Escape a UTF-8 attribute value like PHP's `htmlspecialchars(ENT_QUOTES|ENT_SUBSTITUTE)`.
///
/// Rust strings are already valid UTF-8. Existing entities are escaped again, as in PHP.
///
/// ```
/// assert_eq!(oxwire_core::escape_attribute("<&\"'é>"), "&lt;&amp;&quot;&#039;é&gt;");
/// ```
pub fn escape_attribute(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        out.push_str(match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#039;",
            _ => {
                out.push(c);
                continue;
            }
        });
    }
    out
}

/// Insert attributes immediately after the single root's tag name, in the supplied order.
///
/// Accepts comments, including morph markers, around the root. Rejects sibling roots and
/// malformed or unbalanced markup rather than guessing where to insert the attributes.
///
/// ```
/// let html = oxwire_core::splice_root("<!--start--><div class='card'>ok</div>", &[("wire:id", "a")])?;
/// assert_eq!(html, "<!--start--><div wire:id=\"a\" class='card'>ok</div>");
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub fn splice_root(html: &str, attributes: &[(&str, &str)]) -> Result<String, Error> {
    let mut names = BTreeSet::new();
    let mut insertion = String::new();
    for &(name, value) in attributes {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
            || !names.insert(name.to_ascii_lowercase())
        {
            return Err(Error::Attribute);
        }
        let _ = write!(insertion, " {name}=\"{}\"", escape_attribute(value));
    }
    let at = root_position(html, &names)?;
    // Livewire v4.4.11, src/Drawer/Utils.php (MIT): splice after the root name without
    // reserializing the rendered template.
    let mut output = String::with_capacity(html.len() + insertion.len());
    output.push_str(&html[..at]);
    output.push_str(&insertion);
    output.push_str(&html[at..]);
    Ok(output)
}

/// Splice the mount attributes in Livewire's order, with an empty effect list when needed.
///
/// ```
/// let html = oxwire_core::mount_html("<div></div>", "{}", &Default::default(), "a", "counter")?;
/// assert!(html.contains("wire:effects=\"[]\""));
/// # Ok::<(), oxwire_core::Error>(())
/// ```
pub fn mount_html(
    html: &str,
    snapshot: &str,
    effects: &Effects,
    id: &str,
    name: &str,
) -> Result<String, Error> {
    let effects = if effects.is_empty() {
        "[]".to_owned()
    } else {
        serde_json::to_string(effects).map_err(|_| Error::Dehydrate)?
    };
    splice_root(
        html,
        &[
            ("wire:snapshot", snapshot),
            ("wire:effects", &effects),
            ("wire:id", id),
            ("wire:name", name),
        ],
    )
}

/// Splice the identity attributes for an HTML update.
///
/// ```
/// assert_eq!(oxwire_core::update_html("<hr>", "a", "rule").ok().as_deref(),
///     Some("<hr wire:id=\"a\" wire:name=\"rule\">"));
/// ```
pub fn update_html(html: &str, id: &str, name: &str) -> Result<String, Error> {
    splice_root(html, &[("wire:id", id), ("wire:name", name)])
}

/// Return the tag name of a balanced markup fragment's root.
///
/// ```
/// assert_eq!(oxwire_core::root_tag("<!-- lead --><main></main>").ok(), Some("main"));
/// ```
pub fn root_tag(html: &str) -> Result<&str, Error> {
    let end = root_position(html, &BTreeSet::new())?;
    html[..end]
        .rsplit_once('<')
        .map(|(_, tag)| tag)
        .ok_or(Error::RootElement)
}

fn root_position(html: &str, inserted_names: &BTreeSet<String>) -> Result<usize, Error> {
    let mut stack: Vec<(&str, bool, usize)> = Vec::new();
    let mut root = None;
    let mut i = 0;
    while i < html.len() {
        let start = &html[i..];
        if let Some((tag, false, open_at)) = stack.last()
            && matches_ascii(
                tag,
                &[
                    "script", "style", "textarea", "title", "xmp", "iframe", "noembed", "noframes",
                ],
            )
        {
            i += raw_end(start, tag).ok_or_else(|| root_at(tag, *open_at))?;
        } else if start.starts_with("<!--") {
            i += start.find("-->").ok_or_else(|| root_at("!--", i))? + 3;
            continue;
        } else if stack.last().is_some_and(|(_, foreign, _)| *foreign) && start.starts_with("<![CDATA[") {
            i += start.find("]]>").ok_or_else(|| root_at("![CDATA[", i))? + 3;
            continue;
        } else if start
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<!doctype"))
            && start.as_bytes().get(9).is_some_and(|b| whitespace(*b))
            && stack.is_empty()
            && root.is_none()
        {
            i += start.find('>').ok_or_else(|| root_at("!doctype", i))? + 1;
            continue;
        } else if !looks_like_tag(start) {
            let count = start[usize::from(start.starts_with('<'))..]
                .find('<')
                .map_or(start.len(), |next| next + usize::from(start.starts_with('<')));
            if stack.is_empty() && !start.as_bytes()[..count].iter().all(|b| whitespace(*b)) {
                return Err(root_at("(text)", i));
            }
            i += count;
            continue;
        }
        let start = &html[i..];
        let closing = start.starts_with("</");
        let offset = if closing { 2 } else { 1 };
        let name_end = offset
            + start.as_bytes()[offset..]
                .iter()
                .take_while(|b| !whitespace(**b) && !b"/><='\"\0".contains(b))
                .count();
        let tag = &start[offset..name_end];
        if tag.is_empty() {
            return Err(root_at(tag, i));
        }
        let attrs = &start[name_end..];
        if closing {
            let tail = attrs.trim_start_matches(|c: char| c.is_ascii() && whitespace(c as u8));
            if !tail.starts_with('>')
                || !stack
                    .pop()
                    .is_some_and(|(open, _, _)| open.eq_ignore_ascii_case(tag))
            {
                return Err(root_at(tag, i));
            }
            i += name_end + attrs.len() - tail.len() + 1;
        } else {
            let is_root = stack.is_empty();
            if is_root && root.replace(i + name_end).is_some() {
                return Err(root_at(tag, i));
            }
            let (len, self_closing) =
                scan_attrs(attrs, is_root.then_some(inserted_names)).map_err(|error| match error {
                    Error::RootElement => root_at(tag, i),
                    other => other,
                })?;
            let foreign = matches_ascii(tag, &["svg", "math"])
                || stack.last().is_some_and(|(parent, foreign, _)| {
                    *foreign && !parent.eq_ignore_ascii_case("foreignObject")
                });
            let void = !foreign
                && matches_ascii(
                    tag,
                    &[
                        "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param",
                        "source", "track", "wbr",
                    ],
                );
            if !void && !(self_closing && foreign) {
                stack.push((tag, foreign, i));
            }
            i += name_end + len;
        }
    }
    if let Some((tag, _, offset)) = stack.last() {
        return Err(root_at(tag, *offset));
    }
    root.ok_or(Error::RootElement)
}

fn root_at(tag: &str, offset: usize) -> Error {
    Error::RootMarkup {
        tag: tag.chars().take(80).collect(),
        offset,
    }
}

fn whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn looks_like_tag(start: &str) -> bool {
    start.strip_prefix('<').is_some_and(|s| {
        s.strip_prefix('/')
            .unwrap_or(s)
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
    })
}

fn matches_ascii(tag: &str, candidates: &[&str]) -> bool {
    candidates.iter().any(|name| tag.eq_ignore_ascii_case(name))
}

fn raw_end(html: &str, tag: &str) -> Option<usize> {
    html.match_indices("</").find_map(|(i, _)| {
        let tail = &html[i + 2..];
        (tail
            .get(..tag.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(tag))
            && tail
                .as_bytes()
                .get(tag.len())
                .is_some_and(|b| *b == b'>' || whitespace(*b)))
        .then_some(i)
    })
}

fn scan_attrs(attrs: &str, inserted: Option<&BTreeSet<String>>) -> Result<(usize, bool), Error> {
    let mut bytes = attrs.as_bytes();
    loop {
        bytes = skip_ws(bytes);
        if bytes.starts_with(b">") {
            return Ok((attrs.len() - bytes.len() + 1, false));
        }
        if bytes.starts_with(b"/>") {
            return Ok((attrs.len() - bytes.len() + 2, true));
        }
        let len = bytes
            .iter()
            .take_while(|b| !whitespace(**b) && !b"/><='\"\0".contains(b))
            .count();
        if len == 0 {
            return Err(Error::RootElement);
        }
        if let Some(inserted) = inserted {
            let name = std::str::from_utf8(&bytes[..len])
                .map_err(|_| Error::RootElement)?
                .to_ascii_lowercase();
            // Livewire v4.4.11, SupportWireModelingNestedComponents::render (MIT).
            // Different modifiers still bind the same root model directive.
            if inserted.contains(&name)
                || (model_directive(&name) && inserted.iter().any(|attr| model_directive(attr)))
            {
                return Err(Error::Attribute);
            }
        }
        bytes = skip_ws(&bytes[len..]);
        if let Some(tail) = bytes.strip_prefix(b"=") {
            bytes = skip_ws(tail);
            // The HTML tokenizer treats a closing angle bracket here as an empty value.
            if bytes.starts_with(b">") {
                continue;
            }
            if let [quote @ (b'"' | b'\''), value @ ..] = bytes {
                let end = value.iter().position(|b| b == quote).ok_or(Error::RootElement)?;
                bytes = &value[end + 1..];
            } else {
                let len = bytes
                    .iter()
                    .take_while(|b| {
                        !whitespace(**b) && **b != b'>' && (inserted.is_none() || !b"<='\"\0".contains(b))
                    })
                    .count();
                if len == 0 {
                    return Err(Error::RootElement);
                }
                bytes = &bytes[len..];
            }
        }
    }
}

fn model_directive(name: &str) -> bool {
    name == "wire:model" || name.starts_with("wire:model.")
}

fn skip_ws(bytes: &[u8]) -> &[u8] {
    &bytes[bytes.iter().take_while(|b| whitespace(**b)).count()..]
}
