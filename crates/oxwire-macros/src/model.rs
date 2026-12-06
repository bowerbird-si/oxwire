use proc_macro2::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, Ident, LitStr, Result, spanned::Spanned as _};

pub(super) fn expand(input: DeriveInput) -> Result<TokenStream> {
    let core = super::core();
    let name = &input.ident;
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "WireModel requires a named framework model",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(input.span(), "WireModel requires named fields"));
    };
    let mut declared: Option<Ident> = None;
    let mut class = None;
    let mut morph = None;
    for attr in input.attrs.iter().filter(|attr| attr.path().is_ident("wire")) {
        attr.parse_nested_meta(|meta| {
            let option = if class.is_none() && meta.path.is_ident("php_class") {
                &mut class
            } else if morph.is_none() && meta.path.is_ident("morph_alias") {
                &mut morph
            } else {
                return Err(meta.error("expected php_class or morph_alias"));
            };
            let label: LitStr = meta.value()?.parse()?;
            if label.value().is_empty() {
                return Err(meta.error("model labels cannot be empty"));
            }
            *option = Some(label);
            Ok(())
        })?;
    }
    for attr in input
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("wire_model"))
    {
        attr.parse_nested_meta(|meta| {
            if declared.is_some() || !meta.path.is_ident("key") {
                return Err(meta.error("expected a single database key field"));
            }
            declared = Some(meta.value()?.parse()?);
            Ok(())
        })?;
    }
    let field = fields
        .named
        .iter()
        .find(|field| {
            if let Some(key) = &declared {
                field.ident.as_ref() == Some(key)
            } else {
                field.attrs.iter().any(|attr| attr.path().is_ident("key"))
            }
        })
        .or_else(|| {
            declared
                .is_none()
                .then(|| {
                    fields
                        .named
                        .iter()
                        .find(|field| field.ident.as_ref().is_some_and(|id| id == "id"))
                })
                .flatten()
        })
        .and_then(|field| field.ident.as_ref())
        .ok_or_else(|| {
            syn::Error::new(
                input.span(),
                "WireModel needs an id field or #[wire_model(key = field)]",
            )
        })?;
    let class = class.map_or_else(
        || quote!(::core::option::Option::None),
        |label| quote!(::core::option::Option::Some(#label)),
    );
    let morph = morph.map_or_else(
        || quote!(::core::option::Option::None),
        |label| quote!(::core::option::Option::Some(#label)),
    );
    Ok(quote! {
        impl #core::WireModel for #name {
            type Key = <Self as ::laravel::model::Model>::Key;
            const PHP_CLASS: ::core::option::Option<&'static ::core::primitive::str> = #class;
            const MORPH_ALIAS: ::core::option::Option<&'static ::core::primitive::str> = #morph;

            fn wire_key(&self) -> Self::Key {
                self.#field.clone()
            }

            async fn load(key: Self::Key) -> #core::Result<::core::option::Option<Self>> {
                Self::find(key).await
            }

            async fn load_many(keys: ::std::vec::Vec<Self::Key>) -> #core::Result<::std::vec::Vec<Self>> {
                Self::find_many(keys).await
            }
        }
    })
}
