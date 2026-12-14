use heck::ToKebabCase as _;
use quote::{format_ident, quote, quote_spanned};
use syn::{
    FnArg, ImplItem, ImplItemFn, ItemImpl, Pat, ReturnType, Type, Visibility, ext::IdentExt as _,
    meta::parser, parse::Parser as _,
};

use super::*;

pub(super) fn component(args: Tokens, mut input: DeriveInput) -> Result<Tokens> {
    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            input.generics.span(),
            "Oxwire components cannot be generic",
        ));
    }
    let Data::Struct(ref mut data) = input.data else {
        return Err(syn::Error::new(
            input.ident.span(),
            "expected an Oxwire component struct",
        ));
    };
    let Fields::Named(ref mut fields) = data.fields else {
        return Err(syn::Error::new(
            data.fields.span(),
            "Oxwire components require named fields",
        ));
    };

    let mut guard: Option<syn::Path> = None;
    let mut name: Option<LitStr> = None;
    let mut view: Option<LitStr> = None;
    let mut template: Option<LitStr> = None;
    let mut template_file: Option<LitStr> = None;
    let mut script: Option<LitStr> = None;
    let mut style: Option<LitStr> = None;
    let mut global_style: Option<LitStr> = None;
    let mut release: Option<LitStr> = None;
    let mut isolate = false;
    let mut lazy = false;
    let mut without_url_pagination = false;
    let mut layout = None;
    let mut title = None;
    let mut other = Vec::new();
    for attr in std::mem::take(&mut input.attrs) {
        if attr.path().is_ident("isolate") {
            if isolate || !matches!(attr.meta, syn::Meta::Path(_)) {
                return Err(syn::Error::new(attr.span(), "expected one bare #[isolate]"));
            }
            isolate = true;
        } else if attr.path().is_ident("layout") {
            set_literal(&mut layout, &attr)?;
        } else if attr.path().is_ident("title") {
            set_literal(&mut title, &attr)?;
        } else {
            other.push(attr);
        }
    }
    input.attrs = other;
    let mut features = Vec::<syn::Expr>::new();
    let mut validate_on_update = false;
    parser(|meta| {
        if meta.path.is_ident("guard") {
            if guard.is_some() {
                return Err(meta.error("duplicate guard option"));
            }
            guard = Some(meta.value()?.parse()?);
            return Ok(());
        }
        if meta.path.is_ident("without_url_pagination") && !without_url_pagination {
            without_url_pagination = true;
            return Ok(());
        }
        if meta.path.is_ident("lazy") && !lazy {
            lazy = true;
            return Ok(());
        }
        if meta.path.is_ident("isolate") && !isolate {
            isolate = true;
            return Ok(());
        }
        if meta.path.is_ident("validate_on_update") {
            if validate_on_update {
                return Err(meta.error("duplicate validate_on_update option"));
            }
            validate_on_update = true;
            return Ok(());
        }
        if meta.path.is_ident("features") {
            let content;
            syn::parenthesized!(content in meta.input);
            features.extend(content.parse_terminated(|input| input.parse(), Token![,])?);
            return Ok(());
        }
        let target = if meta.path.is_ident("name") {
            &mut name
        } else if meta.path.is_ident("view") {
            &mut view
        } else if meta.path.is_ident("template") {
            &mut template
        } else if meta.path.is_ident("template_file") {
            &mut template_file
        } else if meta.path.is_ident("script") {
            &mut script
        } else if meta.path.is_ident("style") {
            &mut style
        } else if meta.path.is_ident("global_style") {
            &mut global_style
        } else if meta.path.is_ident("release") {
            &mut release
        } else if meta.path.is_ident("layout") {
            &mut layout
        } else if meta.path.is_ident("title") {
            &mut title
        } else {
            return Err(meta.error("unrecognized component option"));
        };
        if target.is_some() {
            return Err(meta.error("duplicate component option"));
        }
        *target = Some(meta.value()?.parse()?);
        Ok(())
    })
    .parse2(args)?;
    if [&view, &template, &template_file]
        .into_iter()
        .filter(|option| option.is_some())
        .count()
        > 1
    {
        return Err(syn::Error::new(
            input.ident.span(),
            "choose one of view, template or template_file",
        ));
    }
    let ident = &input.ident;
    let name = name.unwrap_or_else(|| LitStr::new(&ident.to_string().to_kebab_case(), ident.span()));
    if !super::modules::valid_name(&name.value()) {
        return Err(syn::Error::new(
            name.span(),
            "component name must consist of kebab-case segments",
        ));
    }
    let mut assets = super::modules::Assets::default();
    let mut dependencies = Vec::new();
    if let Some(path) = template_file {
        let (source, dependency) = super::modules::file(&path)?;
        template = Some(LitStr::new(&source, path.span()));
        dependencies.push(dependency);
        for (target, filename) in [
            (&mut script, "script.js"),
            (&mut style, "style.css"),
            (&mut global_style, "style.global.css"),
        ] {
            if target.is_none() {
                let name = std::path::Path::new(&path.value()).with_file_name(filename);
                if let Some(base) = std::env::var_os("CARGO_MANIFEST_DIR")
                    && std::path::Path::new(&base).join(&name).is_file()
                {
                    *target = Some(LitStr::new(&name.to_string_lossy(), path.span()));
                }
            }
        }
    }
    let template = template
        .map(|source| super::modules::extract(&source, &mut assets))
        .transpose()?;
    for (kind, path) in [script, style, global_style].into_iter().enumerate() {
        if let Some(path) = path {
            dependencies.push(super::modules::separate(&mut assets, kind, &path)?);
        }
    }
    let modules = assets.tokens();
    let option = |value: Option<LitStr>| match value {
        Some(value) => quote!(::core::option::Option::Some(#value)),
        None => quote!(::core::option::Option::None),
    };
    let view = option(view);
    let release = release.unwrap_or_else(|| LitStr::new("1", Span::call_site()));
    let layout = option(layout);
    let title = option(title);
    let files = match &template {
        Some(source) => quote!(&[("component.blade.html", #source.as_bytes())]),
        None => quote!(&[]),
    };
    let template = option(template);
    let core = core();
    let guard = guard.map(|path| quote!(.with_guard(|cx| ::std::boxed::Box::pin(#path(cx)))));
    let mut mount_fields = Vec::new();
    let mut live_fields = Vec::new();
    let mut form_fields = Vec::new();
    let mut form_updates = Vec::new();
    let mut form_plans = Vec::new();
    let mut remove_props = Vec::new();
    let mut mount_attributes = Vec::new();
    let mut session_keys = std::collections::BTreeSet::new();
    let mut session_declarations = Vec::new();
    let mut dehydrate_attributes = Vec::new();
    let mut reactive = Vec::new();
    let mut modelable = None;
    let mut seeds = Vec::new();
    let mut uploads = Vec::new();
    let mut paginators = None;
    let rename = serde_names(&input.attrs, false, false)?;
    for field in &mut fields.named {
        let opts = options(&field.attrs, true)?;
        let attrs = super::attributes::take(&mut field.attrs)?;
        if attrs.reactive && (attrs.url.is_some() || attrs.session.is_some()) {
            return Err(syn::Error::new(
                field.span(),
                "parent-owned reactive fields cannot use URL or session bindings",
            ));
        }
        let rules = take_upload(&mut field.attrs)?;
        if rules.is_some()
            && (opts.skip
                || opts.leaf
                || opts.as_string
                || attrs.reactive
                || attrs.modelable
                || attrs.url.is_some()
                || attrs.session.is_some()
                || has_serde_skip(&field.attrs)?)
        {
            return Err(syn::Error::new(
                field.span(),
                "upload fields cannot use composition, session, URL or Wire overrides",
            ));
        }
        if opts.skip {
            if attrs.session.is_some() || attrs.url.is_some() || attrs.reactive || attrs.modelable {
                return Err(syn::Error::new(
                    field.span(),
                    "a skipped field cannot use URL, session, reactive or modelable state",
                ));
            }
            if !has_serde_skip(&field.attrs)? {
                field.attrs.push(syn::parse_quote!(#[serde(skip)]));
            }
        } else if let Some(field_name) = &field.ident {
            let raw = field_name.to_string();
            let raw = raw.strip_prefix("r#").unwrap_or(&raw);
            let name =
                serde_names(&field.attrs, true, false)?.unwrap_or_else(|| apply_case(raw, rename.as_deref()));
            let kebab = name.to_kebab_case();
            if name == "paginators" {
                paginators = Some(quote! {
                    fn paginators(&self) -> ::core::option::Option<&#core::Paginators> {
                        #[allow(unused_imports)]
                        use #core::__adapter::NoPagination as _;
                        #core::__adapter::PaginationTarget(&self.#field_name).values()
                    }
                });
            }

            if let Some(rules) = rules {
                let ty = &field.ty;
                uploads.push(quote_spanned! {field.span()=>
                    #core::__adapter::UploadField::new::<#ty>(#name, &[#(#rules),*])
                });
                if !opts.locked {
                    field.attrs.push(syn::parse_quote!(#[locked]));
                }
                seeds.push(quote_spanned! {field.span()=>
                    #name => {
                        self.#field_name = #core::__adapter::prop(#name, value)?;
                        ::core::result::Result::Ok(())
                    }
                });
                remove_props.push(quote! {
                    props.shift_remove(#name);
                    props.shift_remove(#kebab);
                });
                continue;
            }

            if attrs.reactive || attrs.modelable {
                if opts.locked || attrs.reactive && attrs.modelable {
                    return Err(syn::Error::new(
                        field.span(),
                        "a composition field cannot be locked or both reactive and modelable",
                    ));
                }
                if attrs.reactive {
                    reactive.push(name.clone());
                } else if modelable.replace(LitStr::new(&name, field.span())).is_some() {
                    return Err(syn::Error::new(
                        field.span(),
                        "only one modelable field is supported",
                    ));
                }
                seeds.push(quote_spanned! {field.span()=>
                    #name => {
                        self.#field_name = #core::__adapter::prop(#name, value)?;
                        ::core::result::Result::Ok(())
                    }
                });
            }
            live_fields.push(quote_spanned! {field.span()=>
                if top == #name {
                    let result = async {
                        if let ::core::option::Option::Some(plan) = #core::__adapter::validation_plan(cx, || #core::__adapter::RulesTarget(&self.#field_name)
                            .live(relative.as_deref(), #validate_on_update || form_live))?
                        {
                            plan.apply(cx, ::core::option::Option::Some(#name)).await?;
                        }
                        ::core::result::Result::Ok(())
                    }.await;
                    #core::__adapter::recover_validation(self, cx, result)?;
                }
            });
            if !opts.leaf && !opts.as_string {
                let ty = &field.ty;
                form_updates.push(quote_spanned! {field.span()=>
                    if top == #name && #core::__private::Shape::invoke(<#ty as #core::Wire>::shape).is_form() {
                        let result = #core::__adapter::user_callback(|| #core::__adapter::FormTarget(&mut self.#field_name).update(&relative, value, cx))?;
                        #core::__adapter::recover(self, cx, result)?;
                    }
                });
                form_plans.push(quote_spanned! {field.span()=>
                    if #core::__private::Shape::invoke(<#ty as #core::Wire>::shape).is_form() {
                        let form_path = only.and_then(|path| {
                            if path == #name { ::core::option::Option::Some(path) } else { path.strip_prefix(::core::concat!(#name, ".")) }
                        });
                        if form_path.is_some() {
                            delegated = true;
                        }
                        if only.is_none() || form_path.is_some() {
                            if let ::core::option::Option::Some(plan) = #core::__adapter::RulesTarget(&self.#field_name).manual(form_path, overrides)? {
                                plans.push((#name.to_owned(), plan));
                            }
                            if only.is_some() {
                                return ::core::result::Result::Ok(plans);
                            }
                        }
                    }
                });
                form_fields.push(quote_spanned! {field.span()=>
                    if #core::__private::Shape::invoke(<#ty as #core::Wire>::shape).is_form() {
                        #core::__adapter::user_callback(|| #core::__adapter::FormTarget(&mut self.#field_name).boot(cx))??;
                    }
                });
            }
            mount_fields.push(quote_spanned! {field.span()=>
                if let ::core::option::Option::Some(value) = props.get(#name).or_else(|| props.get(#kebab)) {
                    self.#field_name = #core::__adapter::prop(#name, value.clone())?;
                } else if let ::core::option::Option::Some(value) = cx.page_parameter(#name)? {
                    self.#field_name = value;
                }
            });
            remove_props.push(quote! {
                props.shift_remove(#name);
                props.shift_remove(#kebab);
            });
            let attribute_start = mount_attributes.len();
            if let Some(custom) = attrs.session {
                if let Some(literal) = &custom
                    && !matches!(literal.value().as_str(), "" | "0")
                    && !session_keys.insert(literal.value())
                {
                    return Err(syn::Error::new(literal.span(), "colliding Oxwire session key"));
                }
                let owner = quote!(&::std::format!("{}.{}", Self::NAME, #name));
                let shape = if opts.leaf {
                    quote!(#core::__private::Shape::Leaf(#core::__private::Leaf::Opaque))
                } else {
                    let ty = &field.ty;
                    quote!(#core::__private::Shape::invoke(<#ty as #core::Wire>::shape))
                };

                let key = custom.map_or_else(
                    || quote!(::core::option::Option::None),
                    |key| quote!(::core::option::Option::Some(#key)),
                );
                session_declarations.push(quote!((#name, #key)));
                let key = quote!(#core::__adapter::session_key(self, Self::NAME, #name, #key)?);
                mount_attributes.push(quote_spanned! {field.span()=>
                    if let ::core::option::Option::Some(session) = cx.session() {
                        let key = #key;
                        #core::__adapter::restore_session(cx, &session, &key, #owner, #shape, &mut self.#field_name).await?;
                    }
                });
                dehydrate_attributes.push(quote_spanned! {field.span()=>
                    if let ::core::option::Option::Some(session) = cx.session() {
                        let key = #key;
                        #core::__adapter::store_session(cx, &session, &key, #owner, &self.#field_name)?;
                    }
                });
            }
            if let Some(url) = attrs.url {
                if opts.locked {
                    return Err(syn::Error::new(
                        field.span(),
                        "a locked field cannot read browser input from the URL",
                    ));
                }
                let options = url.tokens(&core);
                let mount = if url.raw {
                    quote! {
                        #core::__adapter::require_raw_url_string(&self.#field_name);
                        (#options).mount_raw(cx, #name, self)?;
                    }
                } else {
                    quote!((#options).mount(cx, #name, self)?;)
                };
                mount_attributes.push(quote_spanned! {field.span()=> #mount });
            }
            if mount_attributes.len() == attribute_start + 2 && !attrs.session_first {
                mount_attributes.swap(attribute_start, attribute_start + 1);
            }
        }
    }

    let modelable = option(modelable);
    let capture_reactive =
        (!reactive.is_empty()).then(|| quote!(#core::__adapter::capture_reactive(self, cx)?;));
    Ok(quote! {
        #(#dependencies)*

        #[derive(#core::Wire)]
        #input

        impl #core::Component for #ident {
            const NAME: &'static ::core::primitive::str = #name;
            const VIEW: ::core::option::Option<&'static ::core::primitive::str> = #view;
            const TEMPLATE: ::core::option::Option<&'static ::core::primitive::str> = #template;
            const RELEASE: &'static ::core::primitive::str = #release;
            const ISOLATE: ::core::primitive::bool = #isolate;
            const LAZY: ::core::primitive::bool = #lazy;
            const WITHOUT_URL_PAGINATION: ::core::primitive::bool = #without_url_pagination;
            #paginators

            fn mount_args() -> &'static [&'static ::core::primitive::str] {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__OXWIRE_MOUNT_ARGS
            }

            fn placeholder() -> &'static ::core::primitive::str {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__oxwire_placeholder()
            }

            fn __has_placeholder() -> ::core::primitive::bool {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__OXWIRE_HAS_PLACEHOLDER
            }

            fn apply_mount_props(&mut self, cx: &#core::Cx, props: &#core::__adapter::Props) -> #core::Result<()> {
                let _ = (cx, props);
                #(#mount_fields)*
                ::core::result::Result::Ok(())
            }
            const LAYOUT: ::core::option::Option<&'static ::core::primitive::str> = #layout;
            const TITLE: ::core::option::Option<&'static ::core::primitive::str> = #title;
            const REACTIVE: &'static [&'static ::core::primitive::str] = &[#(#reactive),*];
            const MODELABLE: ::core::option::Option<&'static ::core::primitive::str> = #modelable;

            fn set_composition_prop(&mut self, name: &::core::primitive::str, value: #core::__adapter::Value) -> #core::Result<()> {
                match name {
                    #(#seeds,)*
                    _ => {
                        let _ = value;
                        ::core::result::Result::Err(#core::__adapter::protocol(#core::Error::Child))
                    }
                }
            }

            fn __validation_plans(
                &self, only: ::core::option::Option<&::core::primitive::str>, overrides: &#core::__adapter::Props,
            ) -> #core::Result<::std::vec::Vec<(::std::string::String, #core::__adapter::ValidationPlan)>> {
                #[allow(unused_imports)]
                use #core::__adapter::NoRules as _;
                #[allow(unused_mut)]
                let mut delegated = false;
                let mut plans = ::std::vec::Vec::new();
                #(#form_plans)*
                if !delegated {
                    let root = match #core::__adapter::RulesTarget(self).manual(only, overrides)? {
                        ::core::option::Option::Some(plan) => plan,
                        ::core::option::Option::None => #core::__adapter::ValidationPlan::without_rules(self, only, overrides)?,
                    };
                    plans.push((::std::string::String::new(), root));
                }
                ::core::result::Result::Ok(plans)
            }

            fn __methods() -> &'static [#core::__adapter::MethodSpec] {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__OXWIRE_METHODS
            }

            fn __listeners() -> &'static [(&'static ::core::primitive::str, #core::__adapter::Action<Self>)] {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__OXWIRE_LISTENERS
            }

            fn __dynamic_listeners(&self) -> ::std::vec::Vec<(::std::string::String, &'static ::core::primitive::str)> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                self.__oxwire_dynamic_listeners()
            }

            fn __client_js_names() -> &'static [&'static ::core::primitive::str] {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__OXWIRE_JS_NAMES
            }

            fn __client_js(&mut self) -> #core::Result<#core::__adapter::Props> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                self.__oxwire_client_js()
            }

            fn __mount<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
                props: &'a mut #core::__adapter::Props,
            ) -> #core::__adapter::ActionFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                ::std::boxed::Box::pin(async move {
                    <Self as #core::Component>::apply_mount_props(self, cx, props)?;
                    #(#mount_attributes)*
                    #[allow(unused_imports)]
                    use #core::__adapter::NoQueryString as _;
                    #core::__adapter::QueryTarget(self).mount(cx)?;
                    #capture_reactive
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Boot, cx).await?;
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Initialize, cx).await?;
                    let result = self.__oxwire_mount(cx, props).await?;
                    #(#remove_props)*
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Mount, cx).await?;
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Booted, cx).await?;
                    ::core::result::Result::Ok(result)
                })
            }

            fn __hook<'a>(
                &'a mut self,
                phase: #core::Lifecycle<'a>,
                cx: &'a mut #core::Cx,
            ) -> #core::__adapter::HookFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::{Defaults as _, NoFormHooks as _, NoHooks as _, NoRules as _};
                ::std::boxed::Box::pin(async move {
                    if ::core::matches!(phase, #core::Lifecycle::Boot) {
                        #(#form_fields)*
                    }
                    let form_update = match phase {
                        #core::Lifecycle::Updating(path, value) => ::core::option::Option::Some((path, ::core::option::Option::Some(value))),
                        #core::Lifecycle::Updated(path, _) => ::core::option::Option::Some((path, ::core::option::Option::None)),
                        _ => ::core::option::Option::None,
                    };
                    if let ::core::option::Option::Some((path, value)) = form_update
                        && let [top, tail @ ..] = path.segments()
                        && !tail.is_empty()
                    {
                        let top = *top;
                        let relative = tail.join(".");
                        let _ = (top, &relative, value);
                        #(#form_updates)*
                    }
                    if let #core::Lifecycle::Updated(path, _) = phase
                        && let ::core::option::Option::Some(&top) = path.segments().first()
                    {
                        let field = path.segments().join(".");
                        let is_form = #core::__private::Shape::invoke(<Self as #core::Wire>::shape).fields().iter()
                            .any(|property| property.name == top && #core::__private::Shape::invoke(property.shape).is_form());
                        let form_live = is_form &&
                            #core::__adapter::user_callback(|| #core::__adapter::RulesTarget(&*self).triggers_live(&field))?;
                        let relative = match path.segments() {
                            [_, tail @ ..] if !tail.is_empty() => ::core::option::Option::Some(tail.join(".")),
                            _ if is_form => ::core::option::Option::Some(field.clone()),
                            _ => ::core::option::Option::None,
                        };
                        if !is_form {
                            let result = async {
                                if let ::core::option::Option::Some(plan) = #core::__adapter::validation_plan(cx, || #core::__adapter::RulesTarget(&*self)
                                    .live(::core::option::Option::Some(&field), #validate_on_update))?
                                {
                                    plan.apply(cx, ::core::option::Option::None).await?;
                                }
                                ::core::result::Result::Ok(())
                            }.await;
                            #core::__adapter::recover_validation(self, cx, result)?;
                        }
                        let _ = (&relative, form_live);
                        #(#live_fields)*
                    }
                    if ::core::matches!(phase, #core::Lifecycle::Dehydrate) {
                        #(#dehydrate_attributes)*
                    }
                    let result = #core::__adapter::user_callback(|| #core::__adapter::HookTarget(&mut *self).invoke(phase, cx))?;
                    #core::__adapter::recover(self, cx, result)?;
                    #(
                        let result = #core::__adapter::user_callback(|| #core::Feature::hook(&(#features), self, phase, cx))?;
                        #core::__adapter::recover(self, cx, result)?;
                    )*
                    self.__oxwire_property_hooks(phase, cx).await
                })
            }

            fn __exception(&mut self, error: &#core::__adapter::ApplicationError, cx: &mut #core::Cx) -> #core::Handled {
                #[allow(unused_imports)]
                use #core::__adapter::NoHooks as _;
                let ::core::result::Result::Ok(handled) = #core::__adapter::user_callback(|| #core::__adapter::HookTarget(&mut *self).caught(error, cx)) else {
                    return #core::Handled::Yes;
                };
                if cx.__check_request_limits().is_err() || handled == #core::Handled::Yes {
                    return #core::Handled::Yes;
                }
                #(
                    let ::core::result::Result::Ok(handled) = #core::__adapter::user_callback(|| #core::Feature::exception(&(#features), self, error, cx)) else {
                    return #core::Handled::Yes;
                };
                    if cx.__check_request_limits().is_err() || handled == #core::Handled::Yes {
                        return #core::Handled::Yes;
                    }
                )*
                #core::Handled::No
            }

            fn __before_action(
                &mut self,
                method: &::core::primitive::str,
                cx: &mut #core::Cx,
            ) -> #core::Result<::core::option::Option<#core::__adapter::Value>> {
                #(
                    let result = #core::__adapter::user_callback(|| #core::Feature::call(&(#features), self, method, cx))?;
                    if let ::core::option::Option::Some(value) = #core::__adapter::recover(self, cx, result)?.flatten() {
                        return ::core::result::Result::Ok(::core::option::Option::Some(value));
                    }
                )*
                let _ = (method, cx);
                ::core::result::Result::Ok(::core::option::Option::None)
            }

            fn __with_view_data<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
            ) -> #core::__adapter::ViewDataFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                self.__oxwire_with(cx)
            }

            fn __session_declarations() -> &'static [(&'static ::core::primitive::str, ::core::option::Option<&'static ::core::primitive::str>)] {
                &[#(#session_declarations),*]
            }

            fn __computed() -> &'static [(#core::__adapter::ComputedSpec, #core::__adapter::Compute<Self>)] {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Self::__OXWIRE_COMPUTED
            }

            fn __dispatch<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
                call: #core::Call,
            ) -> #core::__adapter::ActionFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                self.__oxwire_dispatch(cx, call)
            }
        }

        #core::__adapter::inventory::submit! {
            #core::__adapter::Registration::new::<#ident>(#files).with_uploads(&[#(#uploads),*]).with_modules(#modules) #guard
        }
    })
}

fn take_upload(attrs: &mut Vec<Attribute>) -> Result<Option<Vec<Tokens>>> {
    let core = core();
    let mut upload = None;
    for attr in std::mem::take(attrs) {
        if !attr.path().is_ident("upload") {
            attrs.push(attr);
            continue;
        }
        if upload.is_some() {
            return Err(syn::Error::new(attr.span(), "duplicate upload attribute"));
        }
        let mut rules = Vec::new();
        if matches!(attr.meta, syn::Meta::List(_)) {
            attr.parse_nested_meta(|meta| {
                let p = quote!(#core::UploadRule);
                let rule = if meta.path.is_ident("file") {
                    quote!(#p::File)
                } else if meta.path.is_ident("image") {
                    quote!(#p::Image)
                } else if meta.path.is_ident("max_kilobytes") || meta.path.is_ident("min_kilobytes") {
                    let args;
                    syn::parenthesized!(args in meta.input);
                    let size: syn::LitInt = args.parse()?;
                    if !args.is_empty() {
                        return Err(args.error("expected a size in kilobytes"));
                    }
                    if meta.path.is_ident("max_kilobytes") {
                        quote!(#p::MaxKilobytes(#size))
                    } else {
                        quote!(#p::MinKilobytes(#size))
                    }
                } else if meta.path.is_ident("mimes") {
                    let args;
                    syn::parenthesized!(args in meta.input);
                    let mimes = args.parse_terminated(|input| input.parse::<LitStr>(), Token![,])?;
                    quote!(#p::Mimes(&[#mimes]))
                } else {
                    return Err(meta.error("unsupported upload rule"));
                };
                rules.push(rule);
                Ok(())
            })?;
        } else if !matches!(attr.meta, syn::Meta::Path(_)) {
            return Err(syn::Error::new(attr.span(), "expected #[upload(...)]"));
        }
        upload = Some(rules);
    }
    Ok(upload)
}

fn set_literal(target: &mut Option<LitStr>, attr: &Attribute) -> Result<()> {
    if target.is_some() {
        return Err(syn::Error::new(attr.span(), "duplicate Oxwire attribute"));
    }
    *target = Some(attr.parse_args()?);
    Ok(())
}

#[derive(Default)]
struct MethodOptions {
    listeners: Vec<LitStr>,
    renderless: bool,
    asynchronous: bool,
    json: bool,
    js: bool,
    skip_transition: bool,
    transition: Option<LitStr>,
    policies: Vec<(syn::Path, Vec<Ident>)>,
}

impl MethodOptions {
    fn take(method: &mut ImplItemFn) -> Result<Self> {
        let mut options = Self::default();
        for attr in std::mem::take(&mut method.attrs) {
            let path = attr.path();
            let flag = if path.is_ident("renderless") {
                &mut options.renderless
            } else if path.is_ident("async_action") {
                &mut options.asynchronous
            } else if path.is_ident("json") {
                &mut options.json
            } else if path.is_ident("js") {
                &mut options.js
            } else if path.is_ident("on") {
                options.listeners.push(attr.parse_args()?);
                continue;
            } else if path.is_ident("transition") {
                if !matches!(attr.meta, syn::Meta::Path(_)) {
                    attr.parse_args_with(|input: syn::parse::ParseStream<'_>| {
                        if input.peek(LitStr) {
                            if options.transition.is_some() {
                                return Err(input.error("duplicate transition type"));
                            }
                            options.transition = Some(input.parse()?);
                            if input.is_empty() {
                                return Ok(());
                            }
                            input.parse::<Token![,]>()?;
                        }
                        let flag = input.parse::<Ident>()?;
                        if flag != "skip" || options.skip_transition {
                            return Err(syn::Error::new(flag.span(), "expected one transition skip flag"));
                        }
                        options.skip_transition = true;
                        Ok(())
                    })?;
                }
                continue;
            } else if path.is_ident("authorize") {
                options
                    .policies
                    .push(attr.parse_args_with(|input: syn::parse::ParseStream<'_>| {
                        let policy = input.parse()?;
                        let args = if input.is_empty() {
                            Vec::new()
                        } else {
                            input.parse::<Token![,]>()?;
                            input
                                .parse_terminated(syn::parse::ParseBuffer::parse, Token![,])?
                                .into_iter()
                                .collect()
                        };
                        Ok((policy, args))
                    })?);
                continue;
            } else {
                method.attrs.push(attr);
                continue;
            };
            if *flag || !matches!(attr.meta, syn::Meta::Path(_)) {
                return Err(syn::Error::new(attr.span(), "expected one bare Oxwire attribute"));
            }
            *flag = true;
        }
        if (options.json || options.asynchronous) && !options.listeners.is_empty()
            || options.js
                && (options.json
                    || options.asynchronous
                    || options.renderless
                    || !options.listeners.is_empty()
                    || !options.policies.is_empty()
                    || options.transition.is_some()
                    || options.skip_transition)
        {
            return Err(syn::Error::new(
                method.sig.span(),
                "conflicting Oxwire method attributes",
            ));
        }
        Ok(options)
    }
}

pub(super) fn actions(args: Tokens, mut input: ItemImpl) -> Result<Tokens> {
    if !args.is_empty()
        || input.trait_.is_some()
        || !input.generics.params.is_empty()
        || input.generics.where_clause.is_some()
    {
        return Err(syn::Error::new(
            input.impl_token.span,
            "expected a non-generic inherent actions impl",
        ));
    }

    let core = core();
    let mut arms = Vec::new();
    let mut methods = Vec::new();
    let mut listeners = Vec::new();
    let mut dynamic_listeners = None;
    let mut js_callbacks = Vec::new();
    let mut js_names = Vec::new();
    let mut computed = Vec::new();
    let mut mount = None;
    let mut placeholder = None;
    let mut mount_args = Vec::new();
    let mut with = None;
    let mut hooks = Vec::new();
    for item in &mut input.items {
        let ImplItem::Fn(method) = item else {
            continue;
        };
        if let Some(spec) = super::computed::take(method, &core)? {
            computed.push(spec);
            continue;
        }
        let name = method.sig.ident.to_string();
        let name = name.strip_prefix("r#").unwrap_or(&name);
        if let Some(hook) = property_hook(method, &core)? {
            hooks.push(hook);
            continue;
        }
        if name == "get_listeners" {
            if method.sig.asyncness.is_some()
                || method.sig.inputs.len() != 1
                || !matches!(method.sig.receiver(), Some(r) if matches!(r.kind, syn::ReceiverKind::Reference(_, None, None)))
            {
                return Err(syn::Error::new(method.sig.span(), "get_listeners requires &self"));
            }
            let cfg = method.attrs.iter().filter(|a| a.path().is_ident("cfg"));
            dynamic_listeners = Some(quote! {
                #(#cfg)*
                fn __oxwire_dynamic_listeners(&self) -> ::std::vec::Vec<(::std::string::String, &'static ::core::primitive::str)> {
                    self.get_listeners()
                }
            });
            continue;
        }
        if name == "placeholder" {
            if !method.sig.inputs.is_empty() || method.sig.asyncness.is_some() {
                return Err(syn::Error::new(
                    method.sig.span(),
                    "placeholder must be a static function returning &'static str",
                ));
            }
            placeholder = Some(quote! {
                const __OXWIRE_HAS_PLACEHOLDER: ::core::primitive::bool = true;

                fn __oxwire_placeholder() -> &'static ::core::primitive::str {
                    Self::placeholder()
                }
            });
            continue;
        }
        if name == "with" {
            let cfg: Vec<_> = method
                .attrs
                .iter()
                .filter(|a| a.path().is_ident("cfg"))
                .cloned()
                .collect();
            let call = callback(method, &core, false, false)?;
            with = Some(quote! {
                #(#cfg)*
                fn __oxwire_with<'a>(&'a mut self, cx: &'a mut #core::Cx) -> #core::__adapter::ViewDataFuture<'a> {
                    ::std::boxed::Box::pin(async move { #call })
                }
            });
            continue;
        }
        let options = MethodOptions::take(method)?;
        let is_mount = name == "mount";
        let cfg: Vec<_> = method
            .attrs
            .iter()
            .filter(|a| a.path().is_ident("cfg"))
            .cloned()
            .collect();
        if options.js {
            if is_mount
                || reserved(name)
                || method.sig.asyncness.is_some()
                || method.sig.inputs.len() != 1
                || !matches!(method.sig.receiver(), Some(r) if matches!(r.kind, syn::ReceiverKind::Reference(_, None, _)))
            {
                return Err(syn::Error::new(
                    method.sig.span(),
                    "#[js] takes only &self or &mut self and returns JavaScript text",
                ));
            }
            let ident = &method.sig.ident;
            js_names.push(quote! { #(#cfg)* #name });
            js_callbacks.push(quote! {
                #(#cfg)*
                (#name, |state| state.#ident().into()),
            });
            continue;
        }
        let listens = !options.listeners.is_empty();
        let attributed = listens
            || options.json
            || options.asynchronous
            || options.renderless
            || !options.policies.is_empty()
            || options.transition.is_some()
            || options.skip_transition;
        if attributed
            && (is_mount || reserved(name) || (!listens && !matches!(method.vis, Visibility::Public(_))))
        {
            return Err(syn::Error::new(
                method.sig.span(),
                "this Oxwire attribute requires an action or listener",
            ));
        }
        if !is_mount && !listens && (!matches!(method.vis, Visibility::Public(_)) || reserved(name)) {
            continue;
        }
        if is_mount {
            for arg in &method.sig.inputs {
                if let FnArg::Typed(arg) = arg
                    && let syn::Pat::Ident(ident) = arg.pat.as_ref()
                    && !arg.attrs.iter().any(|attr| {
                        ["cx", "inject", "route", "route_model"]
                            .iter()
                            .any(|name| attr.path().is_ident(name))
                    })
                {
                    let name = ident.ident.to_string();
                    let name = name.trim_start_matches("r#");
                    mount_args.push(name.to_owned());
                    mount_args.push(name.to_kebab_case());
                }
            }
        }
        let call = shim(method, &core, is_mount, &options)?;
        if is_mount {
            if mount.is_some() {
                return Err(syn::Error::new(
                    method.sig.ident.span(),
                    "only one mount per actions impl",
                ));
            }
            mount = Some(quote! {
                #(#cfg)*
                fn __oxwire_mount<'a>(
                    &'a mut self,
                    cx: &'a mut #core::Cx,
                    props: &'a mut #core::__adapter::Props,
                ) -> #core::__adapter::ActionFuture<'a> {
                    ::std::boxed::Box::pin(async move { #call })
                }
            });
        } else {
            for event in &options.listeners {
                listeners.push(quote! {
                    #(#cfg)*
                    (#event, |state, cx, params| ::std::boxed::Box::pin(async move { #call })),
                });
            }
            if !matches!(method.vis, Visibility::Public(_)) {
                continue;
            }
            let json = options.json;
            let asynchronous = options.asynchronous || json;
            methods.push(quote! {
                #(#cfg)*
                #core::__adapter::MethodSpec { name: #name, asynchronous: #asynchronous, json: #json },
            });
            arms.push(quote! {
                #(#cfg)*
                (#name, |state, cx, params| ::std::boxed::Box::pin(async move { #call })),
            });
        }
    }

    hooks.sort_by_key(|(depth, _)| *depth);
    let hooks = hooks.into_iter().map(|(_, hook)| hook);
    let ty = &input.self_ty;
    let cfg = input.attrs.iter().filter(|a| a.path().is_ident("cfg"));
    Ok(quote! {
        #input

        #(#cfg)*
        impl #ty {
            const __OXWIRE_MOUNT_ARGS: &'static [&'static ::core::primitive::str] = &[#(#mount_args),*];
            #mount
            #placeholder
            #dynamic_listeners
            #with

            fn __oxwire_property_hooks<'a>(
                &'a mut self,
                phase: #core::Lifecycle<'a>,
                cx: &'a mut #core::Cx,
            ) -> #core::__adapter::HookFuture<'a> {
                ::std::boxed::Box::pin(async move {
                    #(#hooks)*
                    ::core::result::Result::Ok(())
                })
            }

            const __OXWIRE_COMPUTED: &'static [(#core::__adapter::ComputedSpec, #core::__adapter::Compute<Self>)] = &[
                #(#computed)*
            ];

            const __OXWIRE_METHODS: &'static [#core::__adapter::MethodSpec] = &[#(#methods)*];
            const __OXWIRE_LISTENERS: &'static [(&'static ::core::primitive::str, #core::__adapter::Action<Self>)] = &[#(#listeners)*];

            const __OXWIRE_JS_NAMES: &'static [&'static ::core::primitive::str] = &[#(#js_names),*];

            const __OXWIRE_JS: &'static [
                (&'static ::core::primitive::str, #core::__adapter::ClientJs<Self>)
            ] = &[#(#js_callbacks)*];

            fn __oxwire_client_js(&mut self) -> #core::Result<#core::__adapter::Props> {
                let mut methods = #core::__adapter::Props::new();
                for &(name, callback) in Self::__OXWIRE_JS {
                    let expression = #core::__adapter::user_callback(|| callback(self))?;
                    methods.insert(name.into(), #core::__adapter::Value::String(expression));
                }
                ::core::result::Result::Ok(methods)
            }

            const __OXWIRE_ACTIONS: &'static [(&'static ::core::primitive::str, #core::__adapter::Action<Self>)] = &[
                #(#arms)*
            ];

            fn __oxwire_dispatch<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
                call: #core::Call,
            ) -> #core::__adapter::ActionFuture<'a> {
                if let ::core::option::Option::Some((_, action)) = Self::__OXWIRE_ACTIONS.iter()
                    .find(|(name, _)| *name == call.method.as_str())
                {
                    action(self, cx, call.params)
                } else {
                    ::std::boxed::Box::pin(async { ::core::result::Result::Err(#core::__adapter::unknown_action()) })
                }
            }
        }
    })
}

fn shim(method: &mut ImplItemFn, core: &Tokens, mount: bool, options: &MethodOptions) -> Result<Tokens> {
    let sig = &mut method.sig;
    if !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
        || !matches!(sig.safety, syn::Safety::Default)
        || sig.abi.is_some()
        || sig.variadic.is_some()
        || sig.constness.is_some()
    {
        return Err(syn::Error::new(sig.span(), "unsupported Oxwire method signature"));
    }
    let Some(FnArg::Receiver(receiver)) = sig.inputs.first() else {
        return Err(syn::Error::new(sig.span(), "Oxwire methods require &mut self"));
    };
    if !matches!(receiver.kind, syn::ReceiverKind::Reference(_, None, Some(_))) {
        return Err(syn::Error::new(
            receiver.span(),
            "Oxwire methods require &mut self",
        ));
    }

    let mut bind = Vec::new();
    let mut pass = Vec::new();
    let mut bound = Vec::new();
    let mut has_context = false;
    let mut policy_arguments = std::collections::BTreeMap::new();
    for (i, arg) in sig.inputs.iter_mut().skip(1).enumerate() {
        let FnArg::Typed(arg) = arg else {
            return Err(syn::Error::new(arg.span(), "expected named Oxwire parameter"));
        };
        let Pat::Ident(pat) = arg.pat.as_ref() else {
            return Err(syn::Error::new(
                arg.pat.span(),
                "Oxwire parameters must be identifiers",
            ));
        };
        if pat.by_ref.is_some() || pat.subpat.is_some() {
            return Err(syn::Error::new(
                pat.span(),
                "Oxwire parameters must be plain identifiers",
            ));
        }
        let mut parameter = None;
        for attr in &arg.attrs {
            if matches!(attr.meta, syn::Meta::Path(_))
                && parameter.is_none()
                && ["cx", "inject", "route", "route_model"]
                    .iter()
                    .any(|name| attr.path().is_ident(name))
            {
                parameter = attr.path().get_ident().map(ToString::to_string);
            } else {
                return Err(syn::Error::new(
                    attr.span(),
                    "unsupported Oxwire parameter attribute",
                ));
            }
        }
        arg.attrs.clear();
        let ty = &arg.ty;
        if parameter.as_deref() == Some("cx") {
            if has_context
                || !matches!(ty.as_ref(), Type::Reference(r) if r.mutability.is_some() && r.lifetime.is_none())
            {
                return Err(syn::Error::new(
                    ty.span(),
                    "expected one #[cx] parameter of type &mut Cx",
                ));
            }
            has_context = true;
            pass.push(quote!(cx));
        } else {
            if matches!(
                ty.as_ref(),
                Type::Reference(_) | Type::ImplTrait(_) | Type::Infer(_)
            ) {
                return Err(syn::Error::new(
                    ty.span(),
                    "Oxwire parameters must be owned Deserialize types",
                ));
            }
            let variable = format_ident!("__oxwire_arg_{i}");
            let raw = pat.ident.to_string();
            let name = raw.strip_prefix("r#").unwrap_or(&raw);
            let optional = matches!(ty.as_ref(), Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Option"));
            let source = match parameter.as_deref() {
                Some("inject") => quote!(cx.extract().await?),
                Some("route") if mount => quote!(cx.route_arg(#name)?),
                Some("route_model") if mount => quote!(cx.route_model(#name).await?),
                Some(_) => {
                    return Err(syn::Error::new(
                        ty.span(),
                        "route arguments are only available on mount",
                    ));
                }
                None if mount => {
                    let kebab = name.to_kebab_case();
                    quote!(match cx.page_parameter(#name)? {
                        ::core::option::Option::Some(value) => value,
                        ::core::option::Option::None => #core::__adapter::mount_arg(props, #name, #kebab, #optional)?,
                    })
                }
                None => quote!({
                    #[allow(unused_imports)]
                    use #core::__adapter::DecodeArgument as _;
                    #core::__adapter::Argument::<#ty>::TYPE.decode(&mut args, #name, #optional)?
                }),
            };
            bind.push(quote_spanned! {ty.span()=> let #variable: #ty = #source; });
            policy_arguments.insert(pat.ident.to_string(), variable.clone());
            pass.push(quote!(#variable));
            bound.push(variable);
        }
    }

    let ident = &sig.ident;
    let await_ = sig.asyncness.map(|_| quote!(.await));
    let args =
        (!mount).then(|| quote!(let mut args = #core::__adapter::Arguments::for_action(cx, params).await?;));
    let finish = (!mount).then(|| quote!(args.resolve().await?;));
    let state = if mount { quote!(self) } else { quote!(state) };
    let expression = if sig.asyncness.is_some() {
        quote!(#core::__adapter::user_callback_async(async { #state.#ident(#(#pass),*) #await_ }).await?)
    } else {
        quote!(#core::__adapter::user_callback(|| #state.#ident(#(#pass),*))?)
    };
    let mut early_policies = Vec::new();
    let mut typed_policies = Vec::new();
    for (policy, arguments) in &options.policies {
        if arguments.is_empty() && typed_policies.is_empty() {
            early_policies.push(quote! {
                let decision = #core::__adapter::user_callback_async(async { (#policy)(cx).await }).await?;
                #core::__adapter::authorize_decision(decision)?;
            });
        } else {
            let arguments = arguments
                .iter()
                .map(|name| {
                    policy_arguments
                        .get(&name.to_string())
                        .ok_or_else(|| syn::Error::new(name.span(), "expected an owned action argument"))
                })
                .collect::<Result<Vec<_>>>()?;
            typed_policies.push(quote!(
                let decision = #core::__adapter::user_callback_async(async { (#policy)(cx, #(&#arguments),*).await }).await?;
                #core::__adapter::authorize_decision(decision)?;
            ));
        }
    }
    let before_action = (!mount).then(|| {
        quote!(
            if let ::core::option::Option::Some(value) = <Self as #core::Component>::__before_action(state, ::core::stringify!(#ident), cx)? {
                return ::core::result::Result::Ok(value);
            }
        )
    });
    let renderless = options.renderless.then(|| quote!(cx.renderless_call();));
    let transition = options
        .transition
        .as_ref()
        .map(|kind| quote!(cx.transition(#kind);));
    let skip_transition = options.skip_transition.then(|| quote!(cx.skip_transition();));
    if !mount && sig.asyncness.is_none() && typed_policies.is_empty() {
        let prepare = if returns_result(&sig.output) && !options.json {
            quote! {
                match #expression {
                    ::core::result::Result::Ok(value) => #core::__adapter::Return(value).prepare(),
                    ::core::result::Result::Err(error) => {
                        #core::__adapter::recover(state, cx, ::core::result::Result::Err::<(), _>(error))?;
                        ::core::result::Result::Ok(#core::__adapter::ActionReturn::Json(#core::__adapter::Value::Null))
                    }
                }
            }
        } else {
            let q = returns_result(&sig.output).then(|| quote!(?));
            quote!(#core::__adapter::Return((#expression) #q).prepare())
        };
        return Ok(quote! {
            #(#early_policies)*
            let prepared = {
                #[allow(unused_imports)]
                use #core::__adapter::{InvokeLocal as _, SerializeReturn as _};
                #args
                #(#bind)*
                #core::__adapter::BoundArguments((#(#bound,)*))
                    .invoke(args, |(#(#bound,)*)| {
                        #renderless
                        #transition
                        #skip_transition
                        if let ::core::option::Option::Some(value) =
                            <Self as #core::Component>::__before_action(state, ::core::stringify!(#ident), cx)?
                        {
                            return ::core::result::Result::Ok(#core::__adapter::ActionReturn::Json(value));
                        }
                        #prepare
                    })
            }.await?;
            cx.__check_request_limits()?;
            prepared.effect(cx).await
        });
    }
    let serialize = if mount {
        if returns_result(&sig.output) {
            serialize_callback(core, state, expression)
        } else {
            quote!(#core::__adapter::action_value(#expression))
        }
    } else {
        let prepare = quote!(#core::__adapter::Return(value).prepare());
        if returns_result(&sig.output) && !options.json {
            quote! {
                #[allow(unused_imports)]
                use #core::__adapter::SerializeReturn as _;
                let result = { match #expression {
                    ::core::result::Result::Ok(value) => ::core::result::Result::Ok(#prepare),
                    ::core::result::Result::Err(error) => ::core::result::Result::Err(error),
                }};
                match result {
                    ::core::result::Result::Ok(value) => {
                        cx.__check_request_limits()?;
                        value?.effect(cx).await
                    }
                    ::core::result::Result::Err(error) => {
                        #core::__adapter::recover(state, cx, ::core::result::Result::Err::<(), _>(error))?;
                        ::core::result::Result::Ok(#core::__adapter::Value::Null)
                    }
                }
            }
        } else {
            let q = returns_result(&sig.output).then(|| quote!(?));
            quote! {
                #[allow(unused_imports)]
                use #core::__adapter::SerializeReturn as _;
                let result = {
                    let value = (#expression) #q;
                    #prepare
                }?;
                cx.__check_request_limits()?;
                result.effect(cx).await
            }
        }
    };
    Ok(quote! {
        #(#early_policies)*
        #args
        #(#bind)*
        #finish
        #(#typed_policies)*
        #renderless
        #transition
        #skip_transition
        #before_action
        #serialize
    })
}

pub(super) fn returns_result(output: &ReturnType) -> bool {
    matches!(output, ReturnType::Type(_, ty) if matches!(ty.as_ref(), Type::Path(p)
        if p.path.segments.last().is_some_and(|s| s.ident == "Result")))
}

fn reserved(name: &str) -> bool {
    name.starts_with("__")
        || matches!(
            name,
            "boot"
                | "booted"
                | "exception"
                | "rendering"
                | "rendered"
                | "scriptSrc"
                | "script_src"
                | "placeholder"
                | "render"
        )
        || ["hydrate", "dehydrate", "updating", "updated"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

fn property_hook(method: &mut ImplItemFn, core: &Tokens) -> Result<Option<(usize, Tokens)>> {
    let mut hook = None;
    for (index, attr) in method.attrs.iter().enumerate() {
        for name in ["hydrate", "dehydrate", "updating", "updated"] {
            if attr.path().is_ident(name) {
                if hook.is_some() {
                    return Err(syn::Error::new(
                        attr.span(),
                        "only one lifecycle attribute per method",
                    ));
                }
                hook = Some((index, name));
            }
        }
    }
    let Some((index, kind)) = hook else {
        return Ok(None);
    };
    let attr = method.attrs.remove(index);
    if matches!(method.vis, Visibility::Public(_)) {
        return Err(syn::Error::new(
            method.vis.span(),
            "property hooks must not be public",
        ));
    }
    let segments = attr.parse_args_with(|input: syn::parse::ParseStream<'_>| {
        if input.peek(LitStr) {
            let path: LitStr = input.parse()?;
            return parse_hook_path(&path.value(), path.span());
        }
        let parts = input.parse_terminated(syn::Ident::parse_any, Token![.])?;
        if parts.trailing_punct() {
            return Err(input.error("a property path cannot end in a dot"));
        }
        let path = parts
            .iter()
            .map(|ident| ident.to_string().trim_start_matches("r#").to_owned())
            .collect::<Vec<_>>()
            .join(".");
        parse_hook_path(&path, input.span())
    })?;
    if matches!(kind, "hydrate" | "dehydrate") && segments.len() != 1 {
        return Err(syn::Error::new(
            attr.span(),
            "hydration hooks name a top-level wire property",
        ));
    }
    let property = &segments[0];
    let matches_path = if segments.len() == 1 {
        quote!(path.segments().starts_with(&[#(#segments),*]))
    } else {
        quote!(path.segments() == &[#(#segments),*])
    };
    let predicate = match kind {
        "hydrate" => quote!(::core::matches!(phase, #core::Lifecycle::HydrateProperty(#property))),
        "dehydrate" => quote!(::core::matches!(phase, #core::Lifecycle::DehydrateProperty(#property))),
        "updating" => quote!(let #core::Lifecycle::Updating(path, __value) = phase && #matches_path),
        _ => quote!(let #core::Lifecycle::Updated(path, __value) = phase && #matches_path),
    };
    let cfg: Vec<_> = method
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg"))
        .cloned()
        .collect();
    let write = matches!(kind, "updating" | "updated");
    let call = callback(method, core, true, write)?;
    let key = if segments.len() == 1 {
        quote! {
            let __suffix = (path.segments().len() > 1).then(|| path.segments()[1..].join("."));
            let __key = __suffix.as_deref();
        }
    } else {
        quote!(let __key = path.segments().last().copied();)
    };
    let key = write.then_some(key);
    Ok(Some((
        segments.len(),
        quote! { #(#cfg)* if #predicate { #key #call } },
    )))
}

fn parse_hook_path(path: &str, span: Span) -> Result<Vec<String>> {
    let parts: Vec<_> = path.split('.').map(str::to_owned).collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || p.chars().any(char::is_control))
    {
        Err(syn::Error::new(
            span,
            "expected a non-empty dot-separated property path",
        ))
    } else {
        Ok(parts)
    }
}

fn callback(method: &mut ImplItemFn, core: &Tokens, property: bool, write: bool) -> Result<Tokens> {
    let sig = &mut method.sig;
    let Some(FnArg::Receiver(receiver)) = sig.inputs.first() else {
        return Err(syn::Error::new(sig.span(), "expected a borrowed self receiver"));
    };
    if !matches!(receiver.kind, syn::ReceiverKind::Reference(_, None, _))
        || !sig.generics.params.is_empty()
        || sig.generics.where_clause.is_some()
    {
        return Err(syn::Error::new(
            sig.span(),
            "expected a non-generic method with &self or &mut self",
        ));
    }
    if method.attrs.iter().any(|a| {
        ["computed", "on", "json", "renderless"]
            .iter()
            .any(|n| a.path().is_ident(n))
    }) {
        return Err(syn::Error::new(
            sig.span(),
            "conflicting Oxwire method attributes",
        ));
    }
    let mut pass = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for arg in sig.inputs.iter_mut().skip(1) {
        let FnArg::Typed(arg) = arg else {
            return Err(syn::Error::new(
                arg.span(),
                "expected an attributed hook parameter",
            ));
        };
        let kind = arg
            .attrs
            .first()
            .filter(|attr| arg.attrs.len() == 1 && matches!(attr.meta, syn::Meta::Path(_)))
            .and_then(|attr| attr.path().get_ident())
            .map(ToString::to_string);
        let expression = match kind.as_deref() {
            Some("cx") if matches!(arg.ty.as_ref(), Type::Reference(r) if r.mutability.is_some() && r.lifetime.is_none()) =>
            {
                quote!(cx)
            }
            Some("value") if write => quote!(__value),
            Some("key") if write => quote!(__key),
            _ => {
                return Err(syn::Error::new(
                    arg.span(),
                    if write {
                        "expected #[cx] cx: &mut Cx, #[value] value: &Value or #[key] key: Option<&str>"
                    } else {
                        "expected one optional #[cx] parameter of type &mut Cx"
                    },
                ));
            }
        };
        if !seen.insert(kind) {
            return Err(syn::Error::new(arg.span(), "duplicate hook parameter attribute"));
        }
        arg.attrs.clear();
        pass.push(expression);
    }
    let ident = &sig.ident;
    let await_ = sig.asyncness.map(|_| quote!(.await));
    let expression = if sig.asyncness.is_some() {
        quote!(#core::__adapter::user_callback_async(async { self.#ident(#(#pass),*) #await_ }).await?)
    } else {
        quote!(#core::__adapter::user_callback(|| self.#ident(#(#pass),*))?)
    };
    let fallible = returns_result(&sig.output);
    if property {
        if fallible {
            Ok(quote! {
                let result = #expression;
                let _: ::core::option::Option<()> = #core::__adapter::recover(self, cx, result)?;
            })
        } else {
            Ok(quote! {
                let (): () = #expression;
                cx.__check_request_limits()?;
            })
        }
    } else if fallible {
        Ok(quote! {
            let error = match #expression {
                ::core::result::Result::Ok(value) => {
                    return #core::__adapter::IntoComponentViewData::into_component_view_data(value);
                }
                ::core::result::Result::Err(error) => error,
            };
            #core::__adapter::recover(self, cx, ::core::result::Result::Err::<(), _>(error))?;
            ::core::result::Result::Ok(#core::ComponentViewData::default())
        })
    } else {
        Ok(quote!(#core::__adapter::IntoComponentViewData::into_component_view_data(#expression)))
    }
}

// Serialize successes before borrowing the state or context again. In Rust 2024
// a Result<impl Serialize> may capture either borrow, even if it is an Err.
fn serialize_callback(core: &Tokens, state: Tokens, expression: Tokens) -> Tokens {
    quote! {
        let error = {
            match #expression {
                ::core::result::Result::Ok(value) => return #core::__adapter::action_value(value),
                ::core::result::Result::Err(error) => error,
            }
        };
        #core::__adapter::recover(#state, cx, ::core::result::Result::Err::<(), _>(error))?;
        ::core::result::Result::Ok(#core::__adapter::Value::Null)
    }
}
