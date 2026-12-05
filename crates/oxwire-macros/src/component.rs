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

    let mut name: Option<LitStr> = None;
    let mut view: Option<LitStr> = None;
    let mut template: Option<LitStr> = None;
    let mut features = Vec::<syn::Expr>::new();
    let mut validate_on_update = false;
    parser(|meta| {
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
        } else {
            return Err(meta.error("expected name, view, template, features or validate_on_update"));
        };
        if target.is_some() {
            return Err(meta.error("duplicate component option"));
        }
        *target = Some(meta.value()?.parse()?);
        Ok(())
    })
    .parse2(args)?;
    if let (Some(_), Some(template)) = (&view, &template) {
        return Err(syn::Error::new(template.span(), "choose either view or template"));
    }
    let ident = &input.ident;
    let name = name.unwrap_or_else(|| LitStr::new(&ident.to_string().to_kebab_case(), ident.span()));
    if !name.value().split('-').all(|segment| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    }) {
        return Err(syn::Error::new(name.span(), "component name must be kebab-case"));
    }
    let option = |value: Option<LitStr>| match value {
        Some(value) => quote!(Some(#value)),
        None => quote!(None),
    };
    let view = option(view);
    let files = match &template {
        Some(source) => quote!(&[("component.blade.html", #source.as_bytes())]),
        None => quote!(&[]),
    };
    let template = option(template);
    let core = core();
    let mut mount_fields = Vec::new();
    let mut live_fields = Vec::new();
    let mut remove_props = Vec::new();
    let mut mount_attributes = Vec::new();
    let mut dehydrate_attributes = Vec::new();
    let rename = serde_names(&input.attrs, false, false)?;
    for field in &mut fields.named {
        let opts = options(&field.attrs, true)?;
        let attrs = super::attributes::take(&mut field.attrs)?;
        if opts.skip {
            if attrs.session.is_some() || attrs.url.is_some() {
                return Err(syn::Error::new(
                    field.span(),
                    "a skipped field cannot use URL or session state",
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
            live_fields.push(quote_spanned! {field.span()=>
                if top == #name &&
                    let Some(plan) = #core::__adapter::RulesTarget(&self.#field_name)
                        .live(path.segments().get(1).copied(), #validate_on_update)?
                {
                    plan.apply(cx, #name).await?;
                }
            });
            mount_fields.push(quote_spanned! {field.span()=>
                if let Some(value) = props.get(#name).or_else(|| props.get(#kebab)) {
                    self.#field_name = #core::__adapter::prop(#name, value.clone())?;
                }
            });
            remove_props.push(quote! {
                props.shift_remove(#name);
                props.shift_remove(#kebab);
            });
            if let Some(custom) = attrs.session {
                let key = custom.map_or_else(|| quote!(None), |key| quote!(Some(#key)));
                let key = quote!(#core::__adapter::session_key(self, Self::NAME, #name, #key)?);
                mount_attributes.push(quote_spanned! {field.span()=>
                    if let Some(session) = cx.session() {
                        let key = #key;
                        #core::__adapter::restore_session(&session, &key, &mut self.#field_name);
                    }
                });
                dehydrate_attributes.push(quote_spanned! {field.span()=>
                    if let Some(session) = cx.session() {
                        let key = #key;
                        #core::__adapter::store_session(&session, &key, &self.#field_name)?;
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
                mount_attributes.push(quote_spanned! {field.span()=>
                    (#options).mount(cx, #name, self);
                });
            }
        }
    }

    Ok(quote! {
        #[derive(#core::Wire)]
        #input

        impl #core::Component for #ident {
            const NAME: &'static str = #name;
            const VIEW: Option<&'static str> = #view;
            const TEMPLATE: Option<&'static str> = #template;

            fn __mount<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
                props: &'a mut #core::__adapter::Props,
            ) -> #core::__adapter::ActionFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                Box::pin(async move {
                    #(#mount_fields)*
                    #(#mount_attributes)*
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Boot, cx).await?;
                    let result = self.__oxwire_mount(cx, props).await?;
                    #(#remove_props)*
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Mount, cx).await?;
                    <Self as #core::Component>::__hook(self, #core::Lifecycle::Booted, cx).await?;
                    Ok(result)
                })
            }

            fn __hook<'a>(
                &'a mut self,
                phase: #core::Lifecycle<'a>,
                cx: &'a mut #core::Cx,
            ) -> #core::__adapter::HookFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::{Defaults as _, NoHooks as _, NoRules as _};
                Box::pin(async move {
                    if let #core::Lifecycle::Updated(path) = phase
                        && let Some(&top) = path.segments().first()
                    {
                        if let Some(plan) = #core::__adapter::RulesTarget(&*self)
                            .live(Some(top), #validate_on_update)?
                        {
                            plan.apply(cx, "").await?;
                        }
                        #(#live_fields)*
                    }
                    if matches!(phase, #core::Lifecycle::Dehydrate) {
                        #(#dehydrate_attributes)*
                    }
                    let result = #core::__adapter::HookTarget(&mut *self).invoke(phase, cx);
                    #core::__adapter::recover(self, cx, result)?;
                    #(
                        let result = #core::Feature::hook(&(#features), self, phase, cx);
                        #core::__adapter::recover(self, cx, result)?;
                    )*
                    self.__oxwire_property_hooks(phase, cx).await
                })
            }

            fn __exception(&mut self, error: &#core::__adapter::ApplicationError, cx: &mut #core::Cx) -> #core::Handled {
                #[allow(unused_imports)]
                use #core::__adapter::NoHooks as _;
                if #core::__adapter::HookTarget(&mut *self).caught(error, cx) == #core::Handled::Yes {
                    return #core::Handled::Yes;
                }
                #(
                    if #core::Feature::exception(&(#features), self, error, cx) == #core::Handled::Yes {
                        return #core::Handled::Yes;
                    }
                )*
                #core::Handled::No
            }

            fn __with<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
            ) -> #core::__adapter::ActionFuture<'a> {
                #[allow(unused_imports)]
                use #core::__adapter::Defaults as _;
                self.__oxwire_with(cx)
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
            #core::__adapter::Registration::new::<#ident>(#files)
        }
    })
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
    let mut computed = Vec::new();
    let mut mount = None;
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
        if name == "with" {
            let cfg: Vec<_> = method
                .attrs
                .iter()
                .filter(|a| a.path().is_ident("cfg"))
                .cloned()
                .collect();
            let call = callback(method, &core, false)?;
            with = Some(quote! {
                #(#cfg)*
                fn __oxwire_with<'a>(&'a mut self, cx: &'a mut #core::Cx) -> #core::__adapter::ActionFuture<'a> {
                    Box::pin(async move { #call })
                }
            });
            continue;
        }
        let is_mount = name == "mount";
        if !is_mount && (!matches!(method.vis, Visibility::Public(_)) || reserved(name)) {
            continue;
        }
        let call = shim(method, &core, is_mount)?;
        let cfg = method.attrs.iter().filter(|a| a.path().is_ident("cfg"));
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
                    Box::pin(async move { #call })
                }
            });
        } else {
            arms.push(quote! {
                #(#cfg)*
                (#name, |state, cx, params| Box::pin(async move { #call })),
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
            #mount
            #with

            fn __oxwire_property_hooks<'a>(
                &'a mut self,
                phase: #core::Lifecycle<'a>,
                cx: &'a mut #core::Cx,
            ) -> #core::__adapter::HookFuture<'a> {
                Box::pin(async move {
                    #(#hooks)*
                    Ok(())
                })
            }

            const __OXWIRE_COMPUTED: &'static [(#core::__adapter::ComputedSpec, #core::__adapter::Compute<Self>)] = &[
                #(#computed)*
            ];

            const __OXWIRE_ACTIONS: &'static [(&'static str, #core::__adapter::Action<Self>)] = &[
                #(#arms)*
            ];

            fn __oxwire_dispatch<'a>(
                &'a mut self,
                cx: &'a mut #core::Cx,
                call: #core::Call,
            ) -> #core::__adapter::ActionFuture<'a> {
                if let Some((_, action)) = Self::__OXWIRE_ACTIONS.iter()
                    .find(|(name, _)| *name == call.method.as_str())
                {
                    action(self, cx, call.params)
                } else {
                    Box::pin(async { Err(#core::__adapter::protocol(#core::Error::Snapshot)) })
                }
            }
        }
    })
}

fn shim(method: &mut ImplItemFn, core: &Tokens, mount: bool) -> Result<Tokens> {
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
    if method.attrs.iter().any(|a| {
        [
            "on",
            "computed",
            "updating",
            "updated",
            "renderless",
            "async_action",
            "json",
            "js",
            "transition",
        ]
        .iter()
        .any(|n| a.path().is_ident(n))
    }) {
        return Err(syn::Error::new(
            sig.span(),
            "only plain actions and mount are supported",
        ));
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
    let mut has_context = false;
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
        let mut context = false;
        for attr in &arg.attrs {
            if attr.path().is_ident("cx") && !context && matches!(attr.meta, syn::Meta::Path(_)) {
                context = true;
            } else {
                return Err(syn::Error::new(
                    attr.span(),
                    "unsupported Oxwire parameter attribute",
                ));
            }
        }
        arg.attrs.clear();
        let ty = &arg.ty;
        if context {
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
            let source = if mount {
                let kebab = name.to_kebab_case();
                quote!(#core::__adapter::mount_arg(props, #name, #kebab, #optional)?)
            } else {
                quote!(args.take(#name, #optional)?)
            };
            bind.push(quote_spanned! {ty.span()=> let #variable: #ty = #source; });
            pass.push(quote!(#variable));
        }
    }

    let ident = &sig.ident;
    let await_ = sig.asyncness.map(|_| quote!(.await));
    let args = (!mount).then(|| quote!(let mut args = #core::__adapter::Arguments::new(params);));
    let finish = (!mount).then(|| quote!(args.finish()?;));
    let state = if mount { quote!(self) } else { quote!(state) };
    let expression = quote!(#state.#ident(#(#pass),*) #await_);
    let serialize = if returns_result(&sig.output) {
        serialize_callback(core, state, expression)
    } else {
        quote!(#core::__adapter::action_value(#expression))
    };
    Ok(quote! {
        #args
        #(#bind)*
        #finish
        #serialize
    })
}

pub(super) fn returns_result(output: &ReturnType) -> bool {
    matches!(output, ReturnType::Type(_, ty) if matches!(ty.as_ref(), Type::Path(p)
        if p.path.segments.last().is_some_and(|s| s.ident == "Result")))
}

fn reserved(name: &str) -> bool {
    matches!(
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
    ) || ["hydrate", "dehydrate", "updating", "updated"]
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
    let predicate = match kind {
        "hydrate" => quote!(matches!(phase, #core::Lifecycle::HydrateProperty(#property))),
        "dehydrate" => quote!(matches!(phase, #core::Lifecycle::DehydrateProperty(#property))),
        "updating" => quote!(
            matches!(phase, #core::Lifecycle::Updating(path, _) if path.segments().starts_with(&[#(#segments),*]))
        ),
        _ => quote!(
            matches!(phase, #core::Lifecycle::Updated(path) if path.segments().starts_with(&[#(#segments),*]))
        ),
    };
    let cfg: Vec<_> = method
        .attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg"))
        .cloned()
        .collect();
    let call = callback(method, core, true)?;
    Ok(Some((
        segments.len(),
        quote! { #(#cfg)* if #predicate { #call } },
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

fn callback(method: &mut ImplItemFn, core: &Tokens, property: bool) -> Result<Tokens> {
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
    for arg in sig.inputs.iter_mut().skip(1) {
        let FnArg::Typed(arg) = arg else {
            return Err(syn::Error::new(arg.span(), "expected #[cx] cx: &mut Cx"));
        };
        if !pass.is_empty()
            || arg.attrs.len() != 1
            || !arg.attrs[0].path().is_ident("cx")
            || !matches!(arg.attrs[0].meta, syn::Meta::Path(_))
            || !matches!(arg.ty.as_ref(), Type::Reference(r) if r.mutability.is_some() && r.lifetime.is_none())
        {
            return Err(syn::Error::new(
                arg.span(),
                "expected one optional #[cx] parameter of type &mut Cx",
            ));
        }
        arg.attrs.clear();
        pass.push(quote!(cx));
    }
    let ident = &sig.ident;
    let await_ = sig.asyncness.map(|_| quote!(.await));
    let expression = quote!(self.#ident(#(#pass),*) #await_);
    let fallible = returns_result(&sig.output);
    if property {
        if fallible {
            Ok(quote! {
                let result = #expression;
                let _: Option<()> = #core::__adapter::recover(self, cx, result)?;
            })
        } else {
            Ok(quote!(let (): () = #expression;))
        }
    } else if fallible {
        Ok(serialize_callback(core, quote!(self), expression))
    } else {
        Ok(quote!(#core::__adapter::action_value(#expression)))
    }
}

// Serialize successes before borrowing the state or context again. In Rust 2024
// a Result<impl Serialize> may capture either borrow, even if it is an Err.
fn serialize_callback(core: &Tokens, state: Tokens, expression: Tokens) -> Tokens {
    quote! {
        let error = {
            match #expression {
                Ok(value) => return #core::__adapter::action_value(value),
                Err(error) => error,
            }
        };
        #core::__adapter::recover(#state, cx, Err::<(), _>(error))?;
        Ok(#core::__adapter::Value::Null)
    }
}
