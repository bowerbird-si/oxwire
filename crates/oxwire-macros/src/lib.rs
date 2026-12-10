//! Derive for Oxwire's typed state policy.

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Span, TokenStream as Tokens};
use quote::quote;
use syn::{
    Attribute, Data, DeriveInput, Fields, Ident, LitStr, Result, Token, parse_macro_input,
    spanned::Spanned as _,
};

mod backed_enum;
mod model;
mod modules;
mod script_module;

/// Restore framework models by their database key. The default field is
/// `id`; use `#[wire_model(key = field)]` for another primary key.
///
/// ```ignore
/// use laravel::model::model;
/// #[model]
/// #[derive(oxwire::WireModel)]
/// struct Note { id: i64 }
/// ```
#[proc_macro_derive(WireModel, attributes(wire_model, wire))]
pub fn derive_wire_model(input: TokenStream) -> TokenStream {
    model::expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Generate serde and a typed Livewire enum codec for a fieldless enum.
///
/// Use `#[wire(value = ...)]` on each case. Backings must all be nonempty
/// strings or all be i64 integers. An optional `#[wire(php_class = "...")]`
/// overrides the static Rust type label on the wire.
///
/// ~~~compile_fail
/// #[derive(oxwire::BackedEnum)]
/// enum Status { #[wire(value = "")] Empty }
/// ~~~
#[proc_macro_derive(BackedEnum, attributes(wire))]
pub fn derive_backed_enum(input: TokenStream) -> TokenStream {
    backed_enum::expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Generate a typed `Wire` policy for a named struct or an opaque enum.
///
/// A field can use `#[locked]`, `#[wire(skip)]`, `#[wire(leaf)]`, or
/// `#[wire(as_string)]`. Use `#[wire(key = "id")]` on a struct used as a list element
/// with protected state. With this standalone derive, pair `#[wire(skip)]` with
/// `#[serde(skip)]` so trusted hydration restores the field's default. The
/// component attribute adds `#[serde(skip)]` before the derives expand.
///
/// ```ignore
/// #[derive(oxwire::Wire, serde::Serialize, serde::Deserialize)]
/// struct Line {
///     #[locked]
///     id: u64,
///     quantity: u32,
/// }
/// ```
#[proc_macro_derive(Wire, attributes(wire, locked))]
pub fn derive_wire(input: TokenStream) -> TokenStream {
    expand(&parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Mark a named Rust form with Livewire's form object tuple. Derive serde
/// and Default as usual. An optional php_class label matches the PHP app.
///
/// ~~~ignore
/// #[oxwire::form(php_class = "Checkout")]
/// #[derive(Default, serde::Serialize, serde::Deserialize)]
/// struct Checkout { title: String }
/// ~~~
#[proc_macro_attribute]
pub fn form(args: TokenStream, input: TokenStream) -> TokenStream {
    let core = core();
    let input = parse_macro_input!(input as syn::ItemStruct);
    let args: Tokens = args.into();
    let options = if args.is_empty() {
        quote!(form)
    } else {
        quote!(form, #args)
    };
    quote! {
        #[derive(#core::Wire)]
        #[wire(#options)]
        #input
    }
    .into()
}

#[derive(Default)]
struct Options {
    key: Option<LitStr>,
    skip: bool,
    leaf: bool,
    as_string: bool,
    locked: bool,
    form: bool,
    php_class: Option<LitStr>,
}

fn options(attrs: &[Attribute], field: bool) -> Result<Options> {
    let mut result = Options::default();
    for attr in attrs {
        if attr.path().is_ident("locked") {
            if !field || result.locked || !matches!(attr.meta, syn::Meta::Path(_)) {
                return Err(syn::Error::new(
                    attr.span(),
                    "expected one bare #[locked] on a field",
                ));
            }
            result.locked = true;
        }
        if attr.path().is_ident("wire") {
            attr.parse_nested_meta(|meta| {
                let flag = if field && meta.path.is_ident("skip") {
                    &mut result.skip
                } else if field && meta.path.is_ident("leaf") {
                    &mut result.leaf
                } else if field && meta.path.is_ident("as_string") {
                    &mut result.as_string
                } else if !field && meta.path.is_ident("form") {
                    &mut result.form
                } else if !field && meta.path.is_ident("php_class") && result.php_class.is_none() {
                    let label: LitStr = meta.value()?.parse()?;
                    if label.value().is_empty() {
                        return Err(meta.error("PHP class label cannot be empty"));
                    }
                    result.php_class = Some(label);
                    return Ok(());
                } else if !field && meta.path.is_ident("key") && result.key.is_none() {
                    result.key = Some(meta.value()?.parse()?);
                    return Ok(());
                } else {
                    return Err(meta.error("unrecognized or misplaced Wire option"));
                };
                if *flag {
                    return Err(meta.error("duplicate Wire option"));
                }
                *flag = true;
                Ok(())
            })?;
        }
    }
    if (result.skip && (result.as_string || result.leaf)) || (result.leaf && result.as_string) {
        return Err(syn::Error::new(
            Span::call_site(),
            "skip, leaf and as_string are mutually exclusive",
        ));
    }
    Ok(result)
}

fn core() -> Tokens {
    for name in ["oxwire", "oxwire-core"] {
        match crate_name(name) {
            Ok(FoundCrate::Name(name)) => {
                let ident = Ident::new(&name, Span::call_site());
                return quote!(::#ident);
            }
            Ok(FoundCrate::Itself) => {
                // Absolute name also works in integration tests belonging to that package.
                let ident = Ident::new(&name.replace('-', "_"), Span::call_site());
                return quote!(::#ident);
            }
            Err(_) => {}
        }
    }
    quote!(::oxwire)
}

fn serde_leaf_shape(private: &Tokens, ty: Tokens) -> Tokens {
    quote!({
        use #private::SerdeLeafShape as _;
        (&#private::SerdeLeaf::<#ty>(::core::marker::PhantomData)).serde_leaf_shape()
    })
}

fn serde_integer_shape(private: &Tokens, ty: Tokens) -> Tokens {
    quote!({
        #[allow(unused_imports)]
        use #private::SerdeIntegerShape as _;
        #private::SerdeLeaf::<#ty>::INTEGER_SHAPE
    })
}

fn expand(input: &DeriveInput) -> Result<Tokens> {
    let core = core();
    let p = quote!(#core::__private);
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let opts = options(&input.attrs, false)?;
    if opts.php_class.is_some() && !opts.form {
        return Err(syn::Error::new(
            name.span(),
            "php_class requires a form or a specialized derive",
        ));
    }
    if opts.form && (!matches!(input.data, Data::Struct(_)) || opts.key.is_some()) {
        return Err(syn::Error::new(
            name.span(),
            "a form is a named struct without a list identity",
        ));
    }

    if let Data::Enum(data) = &input.data
        && opts.key.is_none()
    {
        for variant in &data.variants {
            for attr in variant
                .attrs
                .iter()
                .chain(variant.fields.iter().flat_map(|f| &f.attrs))
            {
                if attr.path().is_ident("wire") || attr.path().is_ident("locked") {
                    return Err(syn::Error::new(
                        attr.span(),
                        "Wire enums are opaque; field policies require a named Wire struct",
                    ));
                }
            }
        }
        let serde_shape = serde_leaf_shape(&p, quote!(Self));
        let integer_shape = serde_integer_shape(&p, quote!(Self));
        return Ok(quote! {
            impl #impl_generics #core::Wire for #name #ty_generics #where_clause {
                const __STATIC_SHAPE: #p::StaticShape = #integer_shape;
                fn shape() -> #p::Shape { #serde_shape }
            fn read(&self, path: &[&::core::primitive::str]) -> ::core::result::Result<#p::Value, #core::PathError> {
                    #p::leaf_get(self, path)
                }
                fn edit(&self, path: &[&::core::primitive::str], value: ::core::option::Option<#p::Value>) -> ::core::result::Result<#p::Edit<Self>, #core::PathError> {
                    #p::leaf_edit(path, value, #p::Leaf::Opaque)
                }
            }
        });
    }
    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "Wire requires a named struct or an opaque enum",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(input.span(), "Wire requires named fields"));
    };
    let serde = serde_names(&input.attrs, false, false)?;
    let mut names = std::collections::BTreeSet::new();
    let mut descriptors = Vec::new();
    let mut integer_fields = Vec::new();
    let mut validators = Vec::new();
    let mut readers = Vec::new();
    let mut columns = Vec::new();
    let mut snapshots = Vec::new();
    let mut path_edits = Vec::new();
    let mut path_replays = Vec::new();
    let mut guards = Vec::new();
    let mut merge = Vec::new();
    let mut key_found = false;

    for f in &fields.named {
        let ident = f
            .ident
            .as_ref()
            .ok_or_else(|| syn::Error::new(f.span(), "named field required"))?;
        let raw = ident.to_string();
        let raw = raw.strip_prefix("r#").unwrap_or(&raw);
        let attrs = options(&f.attrs, true)?;
        let rename = serde_names(&f.attrs, true, attrs.skip)?;
        if attrs.skip && !has_serde_skip(&f.attrs)? {
            return Err(syn::Error::new(
                f.span(),
                "standalone #[wire(skip)] requires #[serde(skip)]",
            ));
        }
        let label = rename.unwrap_or_else(|| apply_case(raw, serde.as_deref()));
        if label.is_empty()
            || label.contains('.')
            || label.chars().any(char::is_control)
            || !names.insert(label.clone())
        {
            return Err(syn::Error::new(
                f.span(),
                "Wire field names must be distinct, nonempty path segments",
            ));
        }
        let is_key = opts.key.as_ref().is_some_and(|k| k.value() == label);
        if is_key && attrs.skip {
            return Err(syn::Error::new(f.span(), "the Wire identity cannot be skipped"));
        }
        key_found |= is_key;
        let is_locked = attrs.locked;
        let as_string = attrs.as_string;
        let ty = &f.ty;
        let label = LitStr::new(&label, f.span());
        let shape = if attrs.skip {
            quote!(|| #p::Shape::Skip)
        } else if attrs.leaf {
            let serde_shape = serde_leaf_shape(&p, quote!(#ty));
            quote!(|| #serde_shape)
        } else if as_string {
            quote!(#p::as_string_shape::<#ty>)
        } else {
            quote!(<#ty as #core::Wire>::shape)
        };

        descriptors.push(
            quote!(#p::Field { name: #label, shape: #shape, locked: #is_locked, as_string: #as_string }),
        );
        if !attrs.skip && !as_string {
            let integer_shape = if attrs.leaf {
                serde_integer_shape(&p, quote!(#ty))
            } else {
                quote!(#p::StaticShape::wire::<#ty>())
            };
            integer_fields.push(quote!((#label, #integer_shape)));
        }
        let validate = if attrs.skip {
            quote!(::core::result::Result::Ok(()))
        } else if attrs.leaf {
            quote! {
                if !tail.is_empty() { return ::core::result::Result::Err(#core::PathError::Unknown); }
                value.map_or(::core::result::Result::Ok(()), |value| #p::leaf_edit::<#ty>(tail, ::core::option::Option::Some(value.clone()), #p::Leaf::Opaque).map(::core::mem::drop))
            }
        } else {
            quote!(<#ty as #core::Wire>::validate_input(tail, value))
        };
        validators.push(quote!(#label => { #validate }));
        if attrs.skip {
            readers.push(quote!(#label => ::core::result::Result::Err(#core::PathError::Protected)));
            guards.push(quote!(#label => return ::core::result::Result::Err(#core::PathError::Protected)));
            continue;
        }
        let read = if attrs.leaf {
            quote!(#p::leaf_get(&self.#ident, tail))
        } else if as_string {
            quote!(#p::read_as_string(&self.#ident, tail))
        } else {
            quote!(<#ty as #core::Wire>::read(&self.#ident, tail))
        };
        readers.push(quote!(#label => #read));
        if !attrs.leaf && !as_string {
            columns.push(quote!(#label => <#ty as #core::Wire>::read_column(&self.#ident, tail, field)));
        }
        let snapshot = if attrs.leaf {
            quote!(#p::snapshot_serde(&self.#ident))
        } else {
            quote!(<#ty as #core::Wire>::snapshot_value(&self.#ident))
        };
        snapshots.push(quote!((#label.to_owned(), #snapshot?)));

        let edit = if attrs.leaf {
            quote!(#p::leaf_edit::<#ty>(tail, value, #p::Leaf::Opaque))
        } else {
            quote!(<#ty as #core::Wire>::edit(&self.#ident, tail, value))
        };
        if !is_locked && !is_key {
            let replay = if attrs.leaf {
                edit.clone()
            } else {
                quote!(<#ty as #core::Wire>::edit_after_hook(&self.#ident, tail, value))
            };
            path_replays.push(quote!(#label => {
                let edit = #replay?;
                ::core::result::Result::Ok(::std::boxed::Box::new(move |state| edit(&mut state.#ident)))
            }));
            path_edits.push(quote!(#label => {
                let edit = #edit?;
                ::core::result::Result::Ok(::std::boxed::Box::new(move |state| edit(&mut state.#ident)))
            }));
        }
        let is_guarded = quote!(#is_locked || #is_key || #p::protected_echo(#p::Shape::invoke(#shape)));
        guards.push(quote!(#label => {
            if #is_guarded {
                let tail: &[&::core::primitive::str] = &[];
                if !#p::Shape::invoke(#shape).same_protected_value(&#read?, incoming) {
                    return ::core::result::Result::Err(#core::PathError::Protected);
                }
            }
        }));
        merge.push(quote!(#label => {
            if !(#is_guarded) {
                let tail: &[&::core::primitive::str] = &[];
                let value = ::core::option::Option::Some(incoming);
                let edit = #edit?;
                edits.push(::std::boxed::Box::new(move |state| edit(&mut state.#ident)));
            }
        }));
    }
    if let Some(key) = &opts.key
        && !key_found
    {
        return Err(syn::Error::new(
            key.span(),
            "identity must name a Wire field (after serde renaming)",
        ));
    }
    let key = opts.key.map_or_else(
        || quote!(::core::option::Option::None::<&::core::primitive::str>),
        |key| quote!(::core::option::Option::Some(#key)),
    );

    let is_form = opts.form;
    let named_shape = quote!(#p::Shape::named::<Self>(const { &[#(#descriptors),*] }, #key));
    let shape = if opts.form {
        let class = opts
            .php_class
            .unwrap_or_else(|| LitStr::new(&name.to_string(), name.span()));
        quote! {
            #p::Shape::Tagged { key: "form", form: true, class: #class, inner: || #named_shape }
        }
    } else {
        named_shape
    };

    Ok(quote! {
        impl #impl_generics #core::Wire for #name #ty_generics #where_clause {
            const __STATIC_SHAPE: #p::StaticShape = #p::StaticShape::fields(const { &[#(#integer_fields),*] });

            fn shape() -> #p::Shape {
                #shape
            }
            fn snapshot_value(&self) -> ::core::result::Result<#p::Value, #core::Error> {
                ::core::result::Result::Ok(#p::Value::Object([#(#snapshots),*].into_iter().collect()))
            }

            fn validate_input(path: &[&::core::primitive::str], value: ::core::option::Option<&#p::Value>) -> ::core::result::Result<(), #core::PathError> {
                let check = |field: &::core::primitive::str, tail: &[&::core::primitive::str], value: ::core::option::Option<&#p::Value>| match field {
                    #(#validators,)*
                    _ => ::core::result::Result::Err(#core::PathError::Unknown),
                };
                if let ::core::option::Option::Some((head, tail)) = path.split_first() {
                    return check(head, tail, value);
                }
                let shape = #p::Shape::invoke(<Self as #core::Wire>::shape);
                if !shape.protected() {
                    return value.map_or(::core::result::Result::Ok(()), |value| #p::decode_new::<Self>(shape, value.clone()).map(::core::mem::drop));
                }
                match value {
                    ::core::option::Option::Some(#p::Value::Object(fields)) => fields.iter().try_for_each(|(name, value)| check(name, &[], ::core::option::Option::Some(value))),
                    ::core::option::Option::None => ::core::result::Result::Ok(()),
                    _ => ::core::result::Result::Err(#core::PathError::Value),
                }
            }

            fn read(&self, path: &[&::core::primitive::str]) -> ::core::result::Result<#p::Value, #core::PathError> {
                if let ::core::option::Option::Some((head, tail)) = path.split_first() {
                    return match *head {
                        #(#readers,)*
                        _ => ::core::result::Result::Err(#core::PathError::Unknown),
                    };
                }
                let mut value = #p::Value::Object(::core::default::Default::default());
                if let #p::Value::Object(object) = &mut value {
                    for field in #p::Shape::invoke(<Self as #core::Wire>::shape).fields() {
                        if !::core::matches!(#p::Shape::invoke(field.shape), #p::Shape::Skip) {
                            object.insert(field.name.into(), <Self as #core::Wire>::read(self, &[field.name])?);
                        }
                    }
                }
                ::core::result::Result::Ok(value)
            }
            fn read_column(&self, path: &[&::core::primitive::str], field: &::core::primitive::str) -> ::core::result::Result<#p::Map<::std::string::String, #p::Value>, #core::PathError> {
                match path.split_first() {
                    ::core::option::Option::Some((head, tail)) => match *head {
                        #(#columns,)*
                        _ => ::core::result::Result::Err(#core::PathError::Unknown),
                    },
                    ::core::option::Option::None => ::core::result::Result::Err(#core::PathError::Value),
                }
            }
            fn edit_after_hook(&self, path: &[&::core::primitive::str], value: ::core::option::Option<#p::Value>) -> ::core::result::Result<#p::Edit<Self>, #core::PathError> {
                let ::core::option::Option::Some((head, tail)) = path.split_first() else { return <Self as #core::Wire>::edit(self, path, value); };
                #p::Shape::invoke(<Self as #core::Wire>::shape).check_path(path)?;
                if #is_form && tail.is_empty() && value.is_none() {
                    return ::core::result::Result::Err(#core::PathError::UnsupportedUnset);
                }
                match *head {
                    #(#path_replays,)*
                    _ => ::core::result::Result::Err(#core::PathError::Protected),
                }
            }

            fn edit(&self, path: &[&::core::primitive::str], value: ::core::option::Option<#p::Value>) -> ::core::result::Result<#p::Edit<Self>, #core::PathError> {
                if let ::core::option::Option::Some((head, tail)) = path.split_first() {
                    #p::Shape::invoke(<Self as #core::Wire>::shape).check_path(path)?;
                    if #is_form && tail.is_empty() && value.is_none() {
                        return ::core::result::Result::Err(#core::PathError::UnsupportedUnset);
                    }
                    return match *head {
                        #(#path_edits,)*
                        _ => ::core::result::Result::Err(#core::PathError::Protected),
                    };
                }
                let shape = #p::Shape::invoke(<Self as #core::Wire>::shape);
                let value = value.ok_or(if shape.protected() {
                    #core::PathError::Protected
                } else {
                    #core::PathError::Value
                })?;
                if !shape.protected() {
                    let next = #p::decode_new(shape, value)?;
                    return ::core::result::Result::Ok(::std::boxed::Box::new(move |state| *state = next));
                }
                let #p::Value::Object(object) = value else { return ::core::result::Result::Err(#core::PathError::Protected); };
                for (field_name, incoming) in &object {
                    match field_name.as_str() {
                        #(#guards,)*
                        _ => return ::core::result::Result::Err(#core::PathError::Unknown),
                    }
                }
                let mut edits: ::std::vec::Vec<#p::Edit<Self>> = ::std::vec::Vec::new();
                for (field_name, incoming) in object {
                    match field_name.as_str() {
                        #(#merge,)*
                        _ => return ::core::result::Result::Err(#core::PathError::Unknown),
                    }
                }
                ::core::result::Result::Ok(::std::boxed::Box::new(move |state| { for edit in edits { edit(state); } }))
            }
        }
    })
}

fn has_serde_skip(attrs: &[Attribute]) -> Result<bool> {
    let mut skipped = false;
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        let entries =
            attr.parse_args_with(syn::punctuated::Punctuated::<syn::Meta, Token![,]>::parse_terminated)?;
        skipped |= entries
            .iter()
            .any(|entry| matches!(entry, syn::Meta::Path(path) if path.is_ident("skip")));
    }
    Ok(skipped)
}

// A write policy must refer to the same field names as serde in both directions.
// Reject attributes that replace, alias or flatten those fields.
fn serde_names(attrs: &[Attribute], field: bool, skipped: bool) -> Result<Option<String>> {
    let mut rename = None;
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            let rule = if field { "rename" } else { "rename_all" };
            if meta.path.is_ident(rule) {
                if rename.is_some() { return Err(meta.error("duplicate serde wire name")); }
                let value = meta.value()?.parse::<LitStr>()?;
                if !field && !["lowercase", "UPPERCASE", "PascalCase", "camelCase",
                    "snake_case", "SCREAMING_SNAKE_CASE", "kebab-case", "SCREAMING-KEBAB-CASE"]
                    .contains(&value.value().as_str())
                { return Err(meta.error("unknown serde rename_all rule")); }
                rename = Some(value.value());
                return Ok(());
            }
            if meta.path.is_ident("default") || (field && meta.path.is_ident("skip_serializing_if")) {
                if meta.input.peek(Token![=]) { let _: LitStr = meta.value()?.parse()?; }
                return Ok(());
            }
            if (!field && meta.path.is_ident("deny_unknown_fields")) || (skipped && meta.path.is_ident("skip")) {
                return Ok(());
            }
            Err(meta.error("this serde option is not supported on Wire structs or fields; use matching serde and Wire field names"))
        })?;
    }
    Ok(rename)
}

fn apply_case(field: &str, rule: Option<&str>) -> String {
    fn pascal(field: &str) -> String {
        let mut capitalize = true;
        let mut output = String::new();
        for ch in field.chars() {
            if ch == '_' {
                capitalize = true;
            } else {
                output.push(if capitalize { ch.to_ascii_uppercase() } else { ch });
                capitalize = false;
            }
        }
        output
    }
    match rule {
        Some("UPPERCASE" | "SCREAMING_SNAKE_CASE") => field.to_ascii_uppercase(),
        Some("kebab-case") => field.replace('_', "-"),
        Some("SCREAMING-KEBAB-CASE") => field.to_ascii_uppercase().replace('_', "-"),
        Some("PascalCase") => pascal(field),
        Some("camelCase") => {
            let mut field = pascal(field);
            if let Some(first) = field.get_mut(..1) {
                first.make_ascii_lowercase();
            }
            field
        }
        _ => field.to_owned(),
    }
}

mod attributes;
mod component;
mod computed;
mod rules;

/// Register a named, non-generic struct as an Oxwire component and derive its wire policy.
///
/// ```ignore
/// #[oxwire::component(template = "<div>{{ count }}</div>")]
/// #[derive(serde::Serialize, serde::Deserialize, Default)]
/// struct Counter { count: i64 }
/// ```
#[proc_macro_attribute]
pub fn component(args: TokenStream, input: TokenStream) -> TokenStream {
    component::component(args.into(), parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Expose public methods in this inherent impl to the browser. The reserved `mount`
/// method takes named props and is never accessible as an action.
///
/// ```ignore
/// #[oxwire::actions]
/// impl Counter {
///     pub fn increment(&mut self) { self.count += 1; }
/// }
/// ```
#[proc_macro_attribute]
pub fn actions(args: TokenStream, input: TokenStream) -> TokenStream {
    component::actions(args.into(), parse_macro_input!(input as syn::ItemImpl))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Derive Oxwire's runtime validation rules on a serializable struct.
///
/// ```ignore
/// #[derive(serde::Serialize, oxwire::Rules)]
/// struct Profile {
///     #[rules(required, email, live)]
///     email: String,
/// }
/// ```
#[proc_macro_derive(Rules, attributes(rules, validate))]
pub fn rules(input: TokenStream) -> TokenStream {
    rules::expand(parse_macro_input!(input as DeriveInput))
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}
