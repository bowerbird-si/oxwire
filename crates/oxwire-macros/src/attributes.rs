use proc_macro2::TokenStream;
use quote::quote;
use syn::{Attribute, Expr, LitBool, LitStr, Result, Token, spanned::Spanned as _};

#[derive(Default)]
pub(super) struct PropertyAttrs {
    pub session: Option<Option<LitStr>>,
    pub session_first: bool,
    pub url: Option<Url>,
    pub reactive: bool,
    pub modelable: bool,
}

#[derive(Default)]
pub(super) struct Url {
    pub raw: bool,
    alias: Option<LitStr>,
    history: Option<bool>,
    keep: Option<bool>,
    except: Option<Expr>,
    nullable: Option<bool>,
}

pub(super) fn take(attrs: &mut Vec<Attribute>) -> Result<PropertyAttrs> {
    let mut result = PropertyAttrs::default();
    let mut rest = Vec::new();
    for attr in std::mem::take(attrs) {
        if attr.path().is_ident("reactive") || attr.path().is_ident("modelable") {
            let flag = if attr.path().is_ident("reactive") {
                &mut result.reactive
            } else {
                &mut result.modelable
            };
            if *flag || !matches!(attr.meta, syn::Meta::Path(_)) {
                return Err(syn::Error::new(
                    attr.span(),
                    "expected one bare composition attribute",
                ));
            }
            *flag = true;
        } else if attr.path().is_ident("session") {
            if result.session.is_some() {
                return Err(syn::Error::new(attr.span(), "duplicate session attribute"));
            }
            let mut custom = None;
            if !matches!(attr.meta, syn::Meta::Path(_)) {
                attr.parse_nested_meta(|meta| {
                    if !meta.path.is_ident("key") || custom.is_some() {
                        return Err(meta.error("expected a single session key"));
                    }
                    custom = Some(meta.value()?.parse()?);
                    Ok(())
                })?;
            }
            result.session_first = result.url.is_none();
            result.session = Some(custom);
        } else if attr.path().is_ident("url") {
            if result.url.is_some() {
                return Err(syn::Error::new(attr.span(), "duplicate url attribute"));
            }
            let mut url = Url::default();
            if !matches!(attr.meta, syn::Meta::Path(_)) {
                attr.parse_nested_meta(|meta| {
                    if meta.path.is_ident("as") && url.alias.is_none() {
                        url.alias = Some(meta.value()?.parse()?);
                    } else if meta.path.is_ident("except") && url.except.is_none() {
                        url.except = Some(meta.value()?.parse()?);
                    } else if meta.path.is_ident("raw") && !url.raw && !meta.input.peek(Token![=]) {
                        url.raw = true;
                    } else {
                        let target = if meta.path.is_ident("history") {
                            &mut url.history
                        } else if meta.path.is_ident("keep") {
                            &mut url.keep
                        } else if meta.path.is_ident("nullable") {
                            &mut url.nullable
                        } else {
                            return Err(meta.error("unexpected or repeated url option"));
                        };
                        if target.is_some() {
                            return Err(meta.error("duplicate url option"));
                        }
                        *target = Some(if meta.input.peek(Token![=]) {
                            meta.value()?.parse::<LitBool>()?.value
                        } else {
                            true
                        });
                    }
                    Ok(())
                })?;
            }
            result.url = Some(url);
        } else {
            rest.push(attr);
        }
    }
    *attrs = rest;
    Ok(result)
}

impl Url {
    pub(super) fn tokens(&self, core: &TokenStream) -> TokenStream {
        let optional = |value: Option<TokenStream>| {
            value.map_or_else(
                || quote!(::core::option::Option::None),
                |value| quote!(::core::option::Option::Some(#value)),
            )
        };
        let alias = optional(self.alias.as_ref().map(|lit| quote!(#lit)));
        let nullable = optional(self.nullable.map(|value| quote!(#value)));
        let history = self.history.unwrap_or_default();
        let keep = self.keep.unwrap_or_default();
        let except = self.except.as_ref().map_or_else(
            || quote!(#core::__adapter::Value::Null),
            |value| quote!(#core::__adapter::action_value(#value)?),
        );
        quote!(#core::__adapter::Url { alias: #alias, history: #history, keep: #keep, nullable: #nullable, except: #except })
    }
}
