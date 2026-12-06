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
    let mut tagged_clauses = Vec::new();
    for field in &fields.named {
        let Some(ident) = &field.ident else {
            continue;
        };
        let attrs = field.attrs.iter().filter(|attr| attr.path().is_ident("rules"));
        let mut rules = Vec::new();
        let mut tagged = Vec::new();
        let mut label = None;
        let mut live = false;
        let mut nullable = false;
        for attr in attrs {
            if has_serde_skip(&field.attrs)? {
                return Err(syn::Error::new(
                    attr.span(),
                    "skipped fields cannot declare rules",
                ));
            }
            attr.parse_args_with(|stream: ParseStream<'_>| {
                while !stream.is_empty() {
                    let ident = syn::Ident::parse_any(stream)?;
                    match ident.to_string().as_str() {
                        "live" => live = true,
                        "nullable" => nullable = true,
                        "label" => {
                            let args;
                            syn::parenthesized!(args in stream);
                            label = Some(args.parse::<LitStr>()?);
                            if !args.is_empty() {
                                return Err(args.error("expected one field label"));
                            }
                        }
                        "message" => {
                            let args;
                            syn::parenthesized!(args in stream);
                            let name = syn::Ident::parse_any(&args)?;
                            let rule = constructor(&args, name.clone(), &core)?;
                            let tag = name.to_string();
                            tagged.push(quote!(#rule.message(#tag)));
                            args.parse::<Token![,]>()?;
                            let message = args.parse::<LitStr>()?;
                            if !args.is_empty() {
                                return Err(args.error("expected a rule and message"));
                            }
                            rules.push(quote!(#rule.message(#message)));
                        }
                        _ => {
                            let tag = ident.to_string();
                            let rule = constructor(stream, ident, &core)?;
                            tagged.push(quote!(#rule.message(#tag)));
                            rules.push(rule);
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
        if rules.is_empty() {
            if live || nullable || label.is_some() {
                return Err(syn::Error::new(
                    field.span(),
                    "declare at least one runtime validation rule",
                ));
            }
            continue;
        }
        let raw = ident.to_string();
        let field_name = serde_names(&field.attrs, true, false)?
            .unwrap_or_else(|| apply_case(raw.trim_start_matches("r#"), serde_rename.as_deref()));
        let label = label.map(|label| quote!(rules = rules.label(#field_name, #label);));
        let nullable = nullable.then(|| quote!(rules = rules.nullable(#field_name);));
        tagged_clauses.push(quote! {
            if (!live_only || #live) && only.is_none_or(|only| only == #field_name) {
                rules = rules.field(#field_name, [#(#tagged),*]);
                #nullable
            }
        });
        clauses.push(quote! {
            if (!live_only || #live) && only.is_none_or(|only| only == #field_name) {
                rules = rules.field(#field_name, [#(#rules),*]);
                #label
                #nullable
                fields.push(#field_name);
            }
        });
    }
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics #core::Rules for #name #ty_generics #where_clause {
            fn __rules(
                only: ::core::option::Option<&::core::primitive::str>, live_only: ::core::primitive::bool,
            ) -> (#core::__adapter::FrameworkRules, ::std::vec::Vec<&'static ::core::primitive::str>) {
                let mut rules = #core::__adapter::FrameworkRules::new();
                let mut fields = ::std::vec::Vec::new();
                #(#clauses)*
                (rules, fields)
            }

            fn __tagged_rules(only: ::core::option::Option<&::core::primitive::str>, live_only: ::core::primitive::bool) -> ::core::option::Option<#core::__adapter::FrameworkRules> {
                let mut rules = #core::__adapter::FrameworkRules::new();
                #(#tagged_clauses)*
                ::core::option::Option::Some(rules)
            }
        }
    })
}

fn constructor(input: ParseStream<'_>, ident: syn::Ident, core: &Tokens) -> Result<Tokens> {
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
    if arity == usize::MAX {
        if args.is_empty() {
            return Err(syn::Error::new(
                ident.span(),
                "expected at least one rule argument",
            ));
        }
        Ok(quote!(#core::__adapter::Rule::#ident([#(#args),*])))
    } else if args.len() == arity {
        Ok(quote!(#core::__adapter::Rule::#ident(#(#args),*)))
    } else {
        Err(syn::Error::new(
            ident.span(),
            format!("expected {arity} rule arguments"),
        ))
    }
}
