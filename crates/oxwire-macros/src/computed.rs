use heck::ToLowerCamelCase as _;
use quote::quote;
use syn::{FnArg, ImplItemFn, LitInt, LitStr, Result, Token, parse::ParseStream, spanned::Spanned as _};

use super::Tokens;

pub(super) fn take(method: &mut ImplItemFn, core: &Tokens) -> Result<Option<Tokens>> {
    let Some(index) = method.attrs.iter().position(|a| a.path().is_ident("computed")) else {
        return Ok(None);
    };
    let attr = method.attrs.remove(index);
    let mut scope = None;
    let mut key = None;
    let mut seconds = None;
    let mut tags = None;
    if !matches!(attr.meta, syn::Meta::Path(_)) {
        attr.parse_nested_meta(|meta| {
            if (meta.path.is_ident("cache") || meta.path.is_ident("persist")) && scope.is_none() {
                scope = Some(if meta.path.is_ident("cache") {
                    quote!(Component)
                } else {
                    quote!(Instance)
                });
            } else if meta.path.is_ident("key") && key.is_none() {
                key = Some(meta.value()?.parse::<LitStr>()?);
            } else if meta.path.is_ident("seconds") && seconds.is_none() {
                seconds = Some(meta.value()?.parse::<LitInt>()?.base10_parse::<u64>()?);
            } else if meta.path.is_ident("tags") && tags.is_none() {
                let content;
                let input = meta.value()?;
                syn::bracketed!(content in input);
                tags = Some(
                    content.parse_terminated(|input: ParseStream<'_>| input.parse::<LitStr>(), Token![,])?,
                );
            } else {
                return Err(meta.error("unexpected or repeated computed option"));
            }
            Ok(())
        })?;
    }
    if scope.is_none() && (key.is_some() || seconds.is_some() || tags.is_some()) {
        return Err(syn::Error::new(
            attr.span(),
            "computed cache options need either persist or cache",
        ));
    }
    let sig = &method.sig;
    if !matches!(sig.inputs.first(), Some(FnArg::Receiver(r)) if matches!(r.kind, syn::ReceiverKind::Reference(_, None, None)))
        || sig.inputs.len() != 1
        || sig.asyncness.is_some()
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || !matches!(sig.safety, syn::Safety::Default)
    {
        return Err(syn::Error::new(
            sig.span(),
            "computed values require a synchronous fn(&self) with no parameters",
        ));
    }
    if method.attrs.iter().any(|a| {
        [
            "computed",
            "on",
            "updating",
            "updated",
            "hydrate",
            "dehydrate",
            "json",
            "renderless",
        ]
        .iter()
        .any(|name| a.path().is_ident(name))
    }) {
        return Err(syn::Error::new(
            attr.span(),
            "conflicting Oxwire method attributes",
        ));
    }
    let method_name = &sig.ident;
    let name = method_name
        .to_string()
        .trim_start_matches("r#")
        .to_lower_camel_case();
    let scope = scope.unwrap_or_else(|| quote!(Request));
    let key = key.map_or_else(|| quote!(None), |key| quote!(Some(#key)));
    let seconds = seconds.unwrap_or(3600);
    let fallible = super::component::returns_result(&sig.output).then(|| quote!(?));
    let cfg = method.attrs.iter().filter(|a| a.path().is_ident("cfg"));
    Ok(Some(quote! {
        #(#cfg)*
        (
            #core::__adapter::ComputedSpec {
                name: #name, key: #key, seconds: #seconds,
                scope: #core::__adapter::ComputedScope::#scope,
            },
            |state| #core::__adapter::action_value(state.#method_name() #fallible),
        ),
    }))
}
