use std::sync::LazyLock;

use regex::bytes::Regex;

use crate::{Error, Result, component::protocol};

// Livewire 4.4.11, SupportAutoInjectedAssets (MIT). Its RequestHandled
// listener gates on a literal </html>, then injectAssets uses these byte
// patterns globally, even inside comments. PCRE's ASCII \s includes VT.
static HEAD_END: LazyLock<Regex> = LazyLock::new(|| tag(r"<[\x09-\x0d ]*/[\x09-\x0d ]*head[\x09-\x0d ]*>"));
static BODY_END: LazyLock<Regex> = LazyLock::new(|| tag(r"<[\x09-\x0d ]*/[\x09-\x0d ]*body[\x09-\x0d ]*>"));
static HTML_END: LazyLock<Regex> = LazyLock::new(|| tag(r"<[\x09-\x0d ]*/[\x09-\x0d ]*html[\x09-\x0d ]*>"));
static HTML_START: LazyLock<Regex> = LazyLock::new(|| tag(r"<[\x09-\x0d ]*html(?:[\x09-\x0d ][^>])*>"));

fn tag(pattern: &str) -> Regex {
    Regex::new(&format!("(?i-u:{pattern})")).unwrap_or_else(|error| unreachable!("{error}"))
}

pub(super) enum Placement {
    Native,
    ExplicitHead(usize),
}

impl Placement {
    pub(super) fn detect(html: &str) -> Option<Self> {
        if html.contains("</html>") {
            return Some(Self::Native);
        }
        // Keep pre-WP5 Oxwire behavior for captured @assets and preloads,
        // independently of the native gate for client auto-injection.
        const HEAD: &[u8] = b"</head>";
        html.as_bytes()
            .windows(HEAD.len())
            .rposition(|window| window.eq_ignore_ascii_case(HEAD))
            .map(Self::ExplicitHead)
    }

    pub(super) fn insert(self, html: &mut String, head: &str, body: &str, max: usize) -> Result<()> {
        match self {
            Self::Native => {
                if HEAD_END.is_match(html.as_bytes()) && BODY_END.is_match(html.as_bytes()) {
                    insert_at_matches(html, &HEAD_END, false, head, max)?;
                    insert_at_matches(html, &BODY_END, false, body, max)?;
                } else {
                    insert_at_matches(html, &HTML_START, true, head, max)?;
                    insert_at_matches(html, &HTML_END, false, body, max)?;
                }
            }
            Self::ExplicitHead(at) => {
                if head.len() > max.saturating_sub(html.len()) {
                    return Err(protocol(Error::Limit));
                }
                html.insert_str(at, head);
            }
        }
        Ok(())
    }
}

fn insert_at_matches(html: &mut String, tags: &Regex, after: bool, markup: &str, max: usize) -> Result<()> {
    if markup.is_empty() {
        return Ok(());
    }
    let mut matches = tags.find_iter(html.as_bytes()).peekable();
    if matches.peek().is_none() {
        return Ok(());
    }
    let mut available = max.saturating_sub(html.len());
    let mut out = String::with_capacity(html.len());
    let mut prev = 0;
    for tag in matches {
        available = available
            .checked_sub(markup.len())
            .ok_or_else(|| protocol(Error::Limit))?;
        // Each match starts at '<' and ends immediately after '>', so both
        // offsets are UTF-8 boundaries even though PCRE matches bytes.
        let at = if after { tag.end() } else { tag.start() };
        out.push_str(&html[prev..at]);
        out.push_str(markup);
        prev = at;
    }
    out.push_str(&html[prev..]);
    *html = out;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Oracle {
        head_assets: String,
        styles: String,
        scripts: String,
        cases: BTreeMap<String, Record>,
    }

    #[derive(Deserialize)]
    struct Record {
        html: String,
        native: String,
    }

    #[test]
    fn placement_matches_native_page_injection_oracle() -> Result<()> {
        let oracle: Oracle = serde_json::from_str(include_str!(
            "../../../../conformance/native/page-effects/injection.json"
        ))
        .unwrap_or_else(|error| panic!("{error}"));
        let head_assets = &oracle.head_assets;
        let head = format!("{head_assets}{}", oracle.styles);
        for (case, Record { html, native }) in oracle.cases {
            let mut actual = html.clone();
            if case == "missing-html-end" {
                assert_eq!(native, html);
                assert!(matches!(
                    Placement::detect(&html),
                    Some(Placement::ExplicitHead(_))
                ));
            }
            match Placement::detect(&html) {
                Some(placement @ Placement::Native) => {
                    placement.insert(&mut actual, &head, &oracle.scripts, 4096)?;
                    assert_eq!(actual, native, "{case}");
                }
                Some(placement @ Placement::ExplicitHead(_)) => {
                    assert_eq!(case, "missing-html-end");
                    placement.insert(&mut actual, head_assets, "", 4096)?;
                    assert_eq!(actual, html.replace("</head>", &format!("{head_assets}</head>")));
                }
                None => assert_eq!(actual, native, "{case}"),
            }
        }
        Ok(())
    }

    #[test]
    fn repeated_native_matches_charge_the_output_limit() {
        let mut html = "<!-- <html> --><html></html>".to_owned();
        let limit = html.len() + 1;
        assert!(Placement::Native.insert(&mut html, "x", "", limit).is_err());
    }
}
