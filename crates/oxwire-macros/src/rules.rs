use quote::quote;
use syn::{
    Data, DeriveInput, Expr, Fields, LitStr, Result, Token, ext::IdentExt as _, parse::ParseStream,
    spanned::Spanned as _,
};

use super::{Tokens, apply_case, core, has_serde_skip, serde_names};

pub(super) fn expand(input: DeriveInput) -> Result<Tokens> {
    let name = &input.ident;
    let Data::Struct(ref data) = input.data else {
        return Err(syn::Error::new(name.span(), "Rules requires a named struct"));
    };
    let Fields::Named(ref fields) = data.fields else {
        return Err(syn::Error::new(name.span(), "Rules requires named fields"));
    };
    let core = core();
    let serde_rename = serde_names(&input.attrs, false, false)?;
    let mut clauses = Vec::new();
    for field in &fields.named {
        let Some(ident) = &field.ident else { continue };
        let mut attributes = field
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("rules") || a.path().is_ident("validate"))
            .peekable();
        if attributes.peek().is_none() {
            continue;
        }
        let raw = ident.to_string();
        let owner = serde_names(&field.attrs, true, false)?
            .unwrap_or_else(|| apply_case(raw.trim_start_matches("r#"), serde_rename.as_deref()));
        for attr in attributes {
            if has_serde_skip(&field.attrs)? {
                return Err(syn::Error::new(
                    attr.span(),
                    "skipped fields cannot declare rules",
                ));
            }
            let mut field_name = owner.clone();
            let mut rules = Vec::new();
            let mut messages = Vec::new();
            let mut label = None;
            let mut live = attr.path().is_ident("validate");
            let mut nullable = false;
            if !matches!(attr.meta, syn::Meta::Path(_)) {
                attr.parse_args_with(|stream: ParseStream<'_>| {
                    while !stream.is_empty() {
                        let ident = syn::Ident::parse_any(stream)?;
                        match ident.to_string().as_str() {
                            "live" => live = true,
                            "manual" => live = false,
                            "nullable" => nullable = true,
                            "path" | "label" => {
                                let args;
                                syn::parenthesized!(args in stream);
                                let value = args.parse::<LitStr>()?;
                                if !args.is_empty() {
                                    return Err(args.error("expected one string"));
                                }
                                if ident == "path" {
                                    field_name = value.value();
                                } else {
                                    label = Some(value);
                                }
                            }
                            "message" => {
                                let args;
                                syn::parenthesized!(args in stream);
                                let name = syn::Ident::parse_any(&args)?;
                                let tag = name.to_string();
                                let rule = constructor(&args, name, &core)?;
                                args.parse::<Token![,]>()?;
                                let message = args.parse::<LitStr>()?;
                                if !args.is_empty() {
                                    return Err(args.error("expected a rule and message"));
                                }
                                rules.push((tag.clone(), rule));
                                messages.push((tag, message));
                            }
                            _ => {
                                let tag = ident.to_string();
                                let rule = constructor(stream, ident, &core)?;
                                rules.push((tag, rule));
                            }
                        }
                        if stream.is_empty() {
                            break;
                        }
                        stream.parse::<Token![,]>()?;
                    }
                    Ok(())
                })?;
            }
            if rules.is_empty() && !live && label.is_none() {
                return Err(syn::Error::new(
                    attr.span(),
                    "declare validation rules or enable live validation",
                ));
            }
            let label = label.map(|label| quote!(rules = rules.attribute(#field_name, #label);));
            let nullable = nullable.then(|| quote!(rules = rules.nullable(#field_name);));
            let live = live.then(|| quote!(rules = rules.live(#owner);));
            let rules_clause = rules.into_iter().map(|(tag, (rule, dependent))| {
                if dependent {
                    quote!(rules = rules.field_with_paths(#field_name, #tag, |__oxwire_resolve| #rule);)
                } else {
                    quote!(rules = rules.field(#field_name, [(#tag, #rule)]);)
                }
            });
            let messages = messages.into_iter().map(|(rule, message)| {
                // Rule paths escape literal dots, but Laravel looks up
                // inline messages under the restored attribute name.
                let path = field_name.replace("\\.", ".");
                let key = format!("{path}.{rule}");
                quote!(rules = rules.message(#key, #message);)
            });
            clauses.push(quote! { #(#rules_clause)* #label #nullable #live #(#messages)* });
        }
    }
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #core::Rules for #name #ty_generics #where_clause {
            fn definitions() -> #core::ValidationRules {
                #[allow(unused_mut)]
                let mut rules = #core::ValidationRules::new();
                #(#clauses)*
                rules
            }

            fn validation_rules(&self) -> #core::ValidationRules {
                #[allow(unused_imports)]
                use #core::__adapter::NoValidationHooks as _;
                #core::__adapter::ValidationTarget(self).rules()
                    .merge_attributes(<Self as #core::Rules>::definitions())
            }

            fn __defaults(&self) -> #core::ValidationRules {
                #[allow(unused_imports)]
                use #core::__adapter::NoValidationHooks as _;
                #core::__adapter::ValidationTarget(self).defaults()
                    .merge_attributes(<Self as #core::Rules>::definitions())
            }

            fn __prepare(&self, input: &mut #core::__adapter::Props) {
                #[allow(unused_imports)]
                use #core::__adapter::NoValidationHooks as _;
                #core::__adapter::ValidationTarget(self).prepare(input);
            }
        }
    })
}

fn constructor(input: ParseStream<'_>, ident: syn::Ident, core: &Tokens) -> Result<(Tokens, bool)> {
    let key = ident.to_string();
    let arity = match key.as_str() {
        "required" | "filled" | "present" | "missing" | "accepted" | "declined" | "bail" | "email"
        | "string" | "alpha" | "alpha_num" | "alpha_dash" | "ascii" | "lowercase" | "uppercase"
        | "confirmed" | "date" | "datetime" | "json" | "ip" | "ipv4" | "ipv6" | "list" | "distinct" => 0,
        "min_length" | "max_length" | "min_value" | "max_value" | "same" | "different" | "lt" | "lte"
        | "gt" | "gte" | "after" | "after_or_equal" | "before" | "before_or_equal" | "date_equals" => 1,
        "between" | "required_if" | "required_unless" => 2,
        "one_of" | "not_one_of" | "starts_with" | "ends_with" | "required_with" | "required_without" => {
            usize::MAX
        }
        _ => {
            return Err(syn::Error::new(
                ident.span(),
                "unsupported Oxwire runtime validation rule",
            ));
        }
    };
    let args = if input.peek(syn::token::Paren) {
        let args;
        syn::parenthesized!(args in input);
        args.parse_terminated(|input| input.parse::<Expr>(), Token![,])?
            .into_iter()
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if args.len() != arity && (arity != usize::MAX || args.is_empty()) {
        let message = if arity == usize::MAX {
            "expected at least one rule argument".to_owned()
        } else {
            format!("expected {arity} rule arguments")
        };
        return Err(syn::Error::new(ident.span(), message));
    }
    // Illuminate's dependent-rule list omits date_equals, even when its
    // argument looks like a field path.
    let dependent = matches!(
        key.as_str(),
        "same"
            | "different"
            | "lt"
            | "lte"
            | "gt"
            | "gte"
            | "after"
            | "after_or_equal"
            | "before"
            | "before_or_equal"
            | "required_if"
            | "required_unless"
            | "required_with"
            | "required_without"
    );
    let args = args.iter().enumerate().map(|(i, arg)| {
        if !dependent {
            quote!(#arg)
        } else if i == 1 && matches!(key.as_str(), "required_if" | "required_unless") {
            quote!({
                #[allow(unused_imports)]
                use #core::__adapter::UnresolvedValue as _;
                #core::__adapter::DependentValue(#arg).resolve(__oxwire_resolve)
            })
        } else {
            quote!(__oxwire_resolve(&::std::convert::Into::<::std::string::String>::into(#arg)))
        }
    });
    let args = if arity == usize::MAX {
        quote!([#(#args),*])
    } else {
        quote!(#(#args),*)
    };
    Ok((quote!(#core::__adapter::Rule::#ident(#args)), dependent))
}
