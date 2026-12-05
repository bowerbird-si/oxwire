use heck::ToKebabCase as _;
use quote::{format_ident, quote, quote_spanned};
use syn::{
    FnArg, ImplItem, ImplItemFn, ItemImpl, Pat, ReturnType, Type, Visibility, meta::parser,
    parse::Parser as _,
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
    parser(|meta| {
        let target = if meta.path.is_ident("name") {
            &mut name
        } else if meta.path.is_ident("view") {
            &mut view
        } else if meta.path.is_ident("template") {
            &mut template
        } else {
            return Err(meta.error("expected name, view or template"));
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
    let rename = serde_names(&input.attrs, false, false)?;
    for field in &mut fields.named {
        let opts = options(&field.attrs, true)?;
        if opts.skip {
            if !has_serde_skip(&field.attrs)? {
                field.attrs.push(syn::parse_quote!(#[serde(skip)]));
            }
        } else if let Some(field_name) = &field.ident {
            let raw = field_name.to_string();
            let raw = raw.strip_prefix("r#").unwrap_or(&raw);
            let name =
                serde_names(&field.attrs, true, false)?.unwrap_or_else(|| apply_case(raw, rename.as_deref()));
            let kebab = name.to_kebab_case();
            mount_fields.push(quote_spanned! {field.span()=>
                if let Some(value) = props.shift_remove(#name).or_else(|| props.shift_remove(#kebab)) {
                    self.#field_name = #core::__adapter::prop(#name, value)?;
                }
            });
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
                    let result = self.__oxwire_mount(cx, props).await?;
                    #(#mount_fields)*
                    Ok(result)
                })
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
    let mut mount = None;
    for item in &mut input.items {
        let ImplItem::Fn(method) = item else {
            continue;
        };
        let name = method.sig.ident.to_string();
        let is_mount = name == "mount";
        if !is_mount
            && (!matches!(method.vis, Visibility::Public(_))
                || matches!(name.as_str(), "placeholder" | "with" | "render"))
        {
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
            let name = name.strip_prefix("r#").unwrap_or(&name);
            arms.push(quote! {
                #(#cfg)*
                (#name, |state, cx, params| Box::pin(async move { #call })),
            });
        }
    }

    let ty = &input.self_ty;
    let cfg = input.attrs.iter().filter(|a| a.path().is_ident("cfg"));
    Ok(quote! {
        #input

        #(#cfg)*
        impl #ty {
            #mount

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
    let propagate = match &sig.output {
        ReturnType::Type(_, ty)
            if matches!(ty.as_ref(), Type::Path(p)
            if p.path.segments.last().is_some_and(|s| s.ident == "Result")) =>
        {
            quote!(?)
        }
        _ => quote!(),
    };
    let args = (!mount).then(|| quote!(let mut args = #core::__adapter::Arguments::new(params);));
    let finish = (!mount).then(|| quote!(args.finish()?;));
    let state = if mount { quote!(self) } else { quote!(state) };
    Ok(quote! {
        #args
        #(#bind)*
        #finish
        let result = #state.#ident(#(#pass),*) #await_ #propagate;
        #core::__adapter::action_value(result)
    })
}
