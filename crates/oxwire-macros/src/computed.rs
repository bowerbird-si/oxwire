use heck::ToLowerCamelCase as _;
use quote::quote;
use syn::{FnArg, ImplItemFn, LitInt, LitStr, Result, ReturnType, Type, spanned::Spanned as _};

use super::Tokens;

pub(super) fn take(method: &mut ImplItemFn, core: &Tokens) -> Result<Option<Tokens>> {
    let Some(index) = method.attrs.iter().position(|a| a.path().is_ident("computed")) else {
        return Ok(None);
    };
    let attr = method.attrs.remove(index);
    let mut cache = false;
    let mut persist = false;
    let mut legacy = false;
    let mut name = None;
    let mut key = None;
    let mut seconds = None;
    if !matches!(attr.meta, syn::Meta::Path(_)) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("cache") && !cache {
                cache = true;
            } else if meta.path.is_ident("persist") && !persist {
                persist = true;
            } else if meta.path.is_ident("legacy") && !legacy {
                legacy = true;
            } else if meta.path.is_ident("name") && name.is_none() {
                name = Some(meta.value()?.parse::<LitStr>()?);
            } else if meta.path.is_ident("key") && key.is_none() {
                key = Some(meta.value()?.parse::<LitStr>()?);
            } else if meta.path.is_ident("seconds") && seconds.is_none() {
                seconds = Some(meta.value()?.parse::<LitInt>()?.base10_parse::<u64>()?);
            } else if meta.path.is_ident("tags") {
                return Err(meta.error("cache tags aren't supported by the framework cache yet"));
            } else {
                return Err(meta.error("unexpected or repeated computed option"));
            }
            Ok(())
        })?;
    }
    if !cache && !persist && (key.is_some() || seconds.is_some()) {
        return Err(syn::Error::new(
            attr.span(),
            "computed cache options need either persist or cache",
        ));
    }
    if legacy && (cache || persist) || !legacy && name.is_some() {
        return Err(syn::Error::new(
            attr.span(),
            "legacy computed names are request-only",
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
    let method_slug = method_name.to_string();
    let mut inferred = method_slug.trim_start_matches("r#");
    if legacy
        && let Some(base) = inferred
            .strip_prefix("get_")
            .and_then(|s| s.strip_suffix("_property"))
    {
        inferred = base;
    }
    let name = name.map_or_else(
        || inferred.to_lower_camel_case(),
        |label| label.value().to_lower_camel_case(),
    );
    if name.is_empty() {
        return Err(syn::Error::new(attr.span(), "computed name cannot be empty"));
    }
    let scope = if persist {
        quote!(Instance)
    } else if cache {
        quote!(Component)
    } else {
        quote!(Request)
    };
    let key = key.map_or_else(
        || quote!(::core::option::Option::None),
        |key| quote!(::core::option::Option::Some(#key)),
    );
    let seconds = seconds.unwrap_or(3600);
    let returned_result = super::component::returns_result(&sig.output);
    let fallible = returned_result.then(|| quote!(?));
    let decode = if cache || persist {
        let ReturnType::Type(_, ty) = &sig.output else {
            return Err(syn::Error::new(
                attr.span(),
                "persisted computed methods need a concrete result type",
            ));
        };
        let ty = if returned_result {
            let Type::Path(path) = ty.as_ref() else {
                return Err(syn::Error::new(ty.span(), "expected Result<T>"));
            };
            let Some(syn::PathSegment {
                arguments: syn::PathArguments::AngleBracketed(args),
                ..
            }) = path.path.segments.last()
            else {
                return Err(syn::Error::new(ty.span(), "expected Result<T>"));
            };
            let Some(syn::GenericArgument::Type(inner)) = args.args.first() else {
                return Err(syn::Error::new(ty.span(), "expected Result<T>"));
            };
            inner
        } else {
            ty.as_ref()
        };
        if matches!(ty, Type::ImplTrait(_)) {
            return Err(syn::Error::new(
                ty.span(),
                "persisted computed methods need a concrete serde result type",
            ));
        }
        quote!(::core::option::Option::Some(#core::__adapter::PersistedComputed::of::<#ty>()))
    } else {
        quote!(::core::option::Option::None)
    };
    let cfg = method.attrs.iter().filter(|a| a.path().is_ident("cfg"));
    Ok(Some(quote! {
        #(#cfg)*
        (
            #core::__adapter::ComputedSpec {
                name: #name, key: #key, seconds: #seconds, legacy: #legacy, decode: #decode,
                scope: #core::__adapter::ComputedScope::#scope,
            },
            |state| #core::__adapter::user_callback(|| #core::__adapter::action_value(state.#method_name() #fallible))?,
        ),
    }))
}
