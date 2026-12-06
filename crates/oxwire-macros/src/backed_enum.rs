use std::collections::BTreeSet;

use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    Data, DeriveInput, Expr, ExprLit, ExprUnary, Fields, Lit, LitStr, Result, UnOp, spanned::Spanned as _,
};

enum Backing {
    Number(i64),
    Text(LitStr),
}

fn parse_backing(expr: Expr) -> Result<Backing> {
    match expr {
        Expr::Lit(ExprLit {
            lit: Lit::Str(value), ..
        }) if !value.value().is_empty() => Ok(Backing::Text(value)),
        Expr::Lit(ExprLit {
            lit: Lit::Str(value), ..
        }) => Err(syn::Error::new(
            value.span(),
            "enum backings cannot be empty strings",
        )),
        Expr::Lit(ExprLit {
            lit: Lit::Int(value), ..
        }) => value.base10_parse().map(Backing::Number),
        Expr::Unary(ExprUnary {
            op: UnOp::Neg(_),
            expr,
            ..
        }) => {
            let Expr::Lit(ExprLit {
                lit: Lit::Int(value), ..
            }) = &*expr
            else {
                return Err(syn::Error::new(expr.span(), "expected an i64 backing literal"));
            };
            let number: i128 = value.base10_parse()?;
            i64::try_from(-number)
                .map(Backing::Number)
                .map_err(|error| syn::Error::new(value.span(), error))
        }
        _ => Err(syn::Error::new(
            expr.span(),
            "expected a nonempty string or i64 backing literal",
        )),
    }
}

pub(super) fn expand(input: DeriveInput) -> Result<TokenStream> {
    let core = super::core();
    let p = quote!(#core::__private);
    let name = &input.ident;
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new(
            name.span(),
            "BackedEnum requires a fieldless enum",
        ));
    };
    if data.variants.is_empty() || !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            name.span(),
            "BackedEnum requires a non-generic enum with cases",
        ));
    }
    let mut class = None;
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("wire")) {
        attr.parse_nested_meta(|meta| {
            if class.is_none() && meta.path.is_ident("php_class") {
                let value: LitStr = meta.value()?.parse()?;
                if value.value().is_empty() {
                    return Err(meta.error("PHP class label cannot be empty"));
                }
                class = Some(value);
                Ok(())
            } else {
                Err(meta.error("expected a single php_class label"))
            }
        })?;
    }
    let class = class.unwrap_or_else(|| LitStr::new(&name.to_string(), name.span()));
    let mut numeric = None;
    let mut seen = BTreeSet::new();
    let mut variants = Vec::new();
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new(
                variant.span(),
                "BackedEnum cases must have no fields",
            ));
        }
        let mut backing = None;
        for attr in variant.attrs.iter().filter(|attr| attr.path().is_ident("wire")) {
            attr.parse_nested_meta(|meta| {
                if backing.is_none() && meta.path.is_ident("value") {
                    backing = Some(parse_backing(meta.value()?.parse()?)?);
                    Ok(())
                } else {
                    Err(meta.error("expected one value backing literal"))
                }
            })?;
        }
        let backing = backing.ok_or_else(|| syn::Error::new(variant.span(), "add #[wire(value = ...)]"))?;
        let is_numeric = matches!(backing, Backing::Number(_));
        if *numeric.get_or_insert(is_numeric) != is_numeric {
            return Err(syn::Error::new(
                variant.span(),
                "all backings must have one scalar type",
            ));
        }
        let (key, value) = match backing {
            Backing::Number(value) => (value.to_string(), quote!(#value)),
            Backing::Text(value) => (value.value(), quote!(#value)),
        };
        if !seen.insert(key) {
            return Err(syn::Error::new(variant.span(), "duplicate enum backing"));
        }
        variants.push((&variant.ident, value));
    }
    let (codec, serializer, deserialize_ty, compare) = if numeric == Some(true) {
        (
            quote!(EnumInteger),
            quote!(serialize_i64),
            quote!(::core::primitive::i64),
            quote!(value),
        )
    } else {
        (
            quote!(EnumString),
            quote!(serialize_str),
            quote!(::std::string::String),
            quote!(value.as_str()),
        )
    };
    let integer_shape = if numeric == Some(true) {
        quote!(INTEGER)
    } else {
        quote!(DEFERRED)
    };
    let serialize = variants
        .iter()
        .map(|(case, value)| quote!(Self::#case => serializer.#serializer(#value)));
    let deserialize = variants
        .iter()
        .map(|(case, value)| quote!(#value => ::core::result::Result::Ok(Self::#case)));
    Ok(quote! {
        impl #p::serde::Serialize for #name {
            fn serialize<S: #p::serde::Serializer>(&self, serializer: S) -> ::core::result::Result<S::Ok, S::Error> {
                match self { #(#serialize,)* }
            }
        }
        impl<'de> #p::serde::Deserialize<'de> for #name {
            fn deserialize<D: #p::serde::Deserializer<'de>>(deserializer: D)
            -> ::core::result::Result<Self, D::Error> {
                let value = <#deserialize_ty as #p::serde::Deserialize>::deserialize(deserializer)?;
                match #compare {
                    #(#deserialize,)*
                    _ => ::core::result::Result::Err(<D::Error as #p::serde::de::Error>::custom("unknown backed enum value")),
                }
            }
        }
        impl #core::Wire for #name {
            const __STATIC_SHAPE: #p::StaticShape = #p::StaticShape::#integer_shape;
            fn shape() -> #p::Shape {
                #p::Shape::Scalar(#p::ScalarCodec::#codec(#class))
            }
            fn read(&self, path: &[&::core::primitive::str]) -> ::core::result::Result<#p::Value, #core::PathError> {
                #p::leaf_get(self, path)
            }
            fn edit(&self, path: &[&::core::primitive::str], value: ::core::option::Option<#p::Value>)
            -> ::core::result::Result<#p::Edit<Self>, #core::PathError> {
                #p::scalar_edit(path, value)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_or_mixed_backings() {
        let empty = expand(syn::parse_quote!(
            enum Example {
                #[wire(value = "")]
                Empty,
            }
        ));
        assert!(matches!(empty, Err(e) if e.to_string().contains("cannot be empty")));
        let mixed = expand(syn::parse_quote!(
            enum Example {
                #[wire(value = "a")]
                A,
                #[wire(value = 2)]
                B,
            }
        ));
        assert!(matches!(mixed, Err(e) if e.to_string().contains("one scalar type")));
    }
}
