//! Controllers, rotas e injeção de serviços do Arara.
#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use std::collections::{HashMap, HashSet};
use syn::{
    Attribute, Error, FnArg, GenericArgument, ImplItem, ItemFn, ItemImpl, LitStr, Meta,
    PathArguments, Result, Signature, Type, parse_macro_input, parse_quote,
};

fn arara() -> Tokens {
    match crate_name("arara-web").or_else(|_| crate_name("arara")) {
        Ok(FoundCrate::Name(name)) => {
            let ident = format_ident!("{name}");
            quote!(::#ident)
        }
        Ok(FoundCrate::Itself) if std::env::var("CARGO_CRATE_NAME").as_deref() == Ok("arara") => {
            quote!(crate)
        }
        // Exemplos e testes de integração pertencem ao pacote arara.
        _ => quote!(::arara),
    }
}

/// Gera `Controller` para um `impl` com métodos `#[get("/itens")]` e
/// `#[post("/itens")]`. O prefixo em `#[controller("/api")]` é opcional.
#[proc_macro_attribute]
pub fn controller(args: TokenStream, input: TokenStream) -> TokenStream {
    let prefix = if args.is_empty() {
        parse_quote!("/")
    } else {
        parse_macro_input!(args as LitStr)
    };
    expand_controller(prefix, parse_macro_input!(input as ItemImpl))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Registra um GET. Em uma função livre gera `fn nome() -> Router` para `App::merge`.
#[proc_macro_attribute]
pub fn get(args: TokenStream, input: TokenStream) -> TokenStream {
    free_route("get", args, input)
}

/// Registra um POST. Em uma função livre gera `fn nome() -> Router` para `App::merge`.
#[proc_macro_attribute]
pub fn post(args: TokenStream, input: TokenStream) -> TokenStream {
    free_route("post", args, input)
}

/// Em um handler livre, converte argumentos `Arc<T>` em extratores `Inject<T>`.
/// Em rotas de macro, marque cada parâmetro desejado com `#[inject]`.
#[proc_macro_attribute]
pub fn inject(args: TokenStream, input: TokenStream) -> TokenStream {
    if !args.is_empty() {
        return Error::new_spanned(Tokens::from(args), "use #[inject] sem opções")
            .into_compile_error()
            .into();
    }
    let mut function = parse_macro_input!(input as ItemFn);
    let path = arara();
    let mut found = false;
    for arg in &mut function.sig.inputs {
        if let FnArg::Typed(arg) = arg
            && let Some(inner) = wrapper(&arg.ty, "Arc")
        {
            let pat = &arg.pat;
            *arg.ty = parse_quote!(#path::Inject<#inner>);
            *arg.pat = parse_quote!(#path::Inject(#pat));
            found = true;
        }
    }
    if !found {
        return Error::new_spanned(function.sig, "o handler precisa de um argumento Arc<T>")
            .into_compile_error()
            .into();
    }
    quote!(#function).into()
}

fn free_route(verb: &str, args: TokenStream, input: TokenStream) -> TokenStream {
    let route = parse_macro_input!(args as LitStr);
    let mut function = parse_macro_input!(input as ItemFn);
    let mut expand = || -> Result<Tokens> {
        let path = arara();
        let (url, _) = route_path("/", &route)?;
        let verb = format_ident!("{verb}");
        mark_services(&mut function.attrs, &mut function.sig)?;
        let handler = handler(&mut function.sig, &path, false)?;
        let attrs = std::mem::take(&mut function.attrs);
        let vis = std::mem::replace(&mut function.vis, syn::Visibility::Inherited);
        let name = &function.sig.ident;
        Ok(quote! {
            #(#attrs)*
            #vis fn #name() -> #path::Router {
                #function
                #path::Router::new().route(#url, #path::axum::routing::#verb(#handler))
            }
        })
    };
    expand().unwrap_or_else(Error::into_compile_error).into()
}

fn named(attr: &Attribute, name: &str) -> bool {
    attr.path().segments.last().is_some_and(|s| s.ident == name)
}

// #[inject] no método inteiro equivale a marcar cada argumento Arc<T>.
fn mark_services(attrs: &mut Vec<Attribute>, sig: &mut Signature) -> Result<()> {
    let Some(pos) = attrs.iter().position(|attr| named(attr, "inject")) else {
        return Ok(());
    };
    let marker = attrs.remove(pos);
    if !matches!(marker.meta, Meta::Path(_)) || attrs.iter().any(|attr| named(attr, "inject")) {
        return Err(Error::new_spanned(
            marker,
            "use #[inject] apenas uma vez, sem opções",
        ));
    }
    let mut found = false;
    for arg in &mut sig.inputs {
        if let FnArg::Typed(param) = arg
            && wrapper(&param.ty, "Arc").is_some()
        {
            param.attrs.push(parse_quote!(#[inject]));
            found = true;
        }
    }
    if !found {
        return Err(Error::new_spanned(
            marker,
            "o handler precisa de um argumento Arc<T>",
        ));
    }
    Ok(())
}

fn expand_controller(prefix: LitStr, mut block: ItemImpl) -> Result<Tokens> {
    if block.trait_.is_some() || !block.generics.params.is_empty() {
        return Err(Error::new_spanned(
            &block.self_ty,
            "use #[controller] em um impl inerente de tipo concreto",
        ));
    }
    let base = prefix.value();
    if !base.starts_with('/') {
        return Err(Error::new_spanned(prefix, "o prefixo deve começar com /"));
    }
    let path = arara();
    let ty = &block.self_ty;
    let mut registrations = Vec::new();
    let mut routes = HashMap::new();
    for item in &mut block.items {
        let ImplItem::Fn(method) = item else { continue };
        let mut markers = Vec::new();
        method.attrs.retain(|attr| {
            if named(attr, "get") || named(attr, "post") {
                markers.push(attr.clone());
                return false;
            }
            true
        });
        let Some(marker) = markers.first() else {
            continue;
        };
        if markers.len() > 1 {
            return Err(Error::new_spanned(&markers[1], "use uma rota por método"));
        }
        let route = marker.parse_args::<LitStr>()?;
        let (url, shape) = route_path(&base, &route)?;
        let verb = if named(marker, "get") { "get" } else { "post" };
        let (previous, verbs) = routes
            .entry(shape)
            .or_insert_with(|| (url.clone(), HashSet::new()));
        if previous != &url || !verbs.insert(verb) {
            return Err(Error::new_spanned(
                marker,
                "rota repetida ou parâmetros incompatíveis",
            ));
        }
        let verb = format_ident!("{verb}");
        mark_services(&mut method.attrs, &mut method.sig)?;
        let handler = handler(&mut method.sig, &path, true)?;
        let cfg = method
            .attrs
            .iter()
            .filter(|attr| attr.path().is_ident("cfg"));
        registrations.push(quote! {
            #(#cfg)*
            let __router = __router.route(#url, #path::axum::routing::#verb(#handler));
        });
    }
    if registrations.is_empty() {
        return Err(Error::new_spanned(
            ty,
            "adicione um método #[get] ou #[post]",
        ));
    }
    let cfg = block
        .attrs
        .iter()
        .filter(|attr| attr.path().is_ident("cfg"));
    Ok(quote! {
        #block
        #(#cfg)*
        impl #path::Controller for #ty {
            fn routes(self) -> #path::Router {
                let __owner = ::std::sync::Arc::new(self);
                let __router = #path::Router::new();
                #(#registrations)*
                __router
            }
        }
    })
}

// Gera um adaptador em vez de reescrever o corpo do método. Assim os testes
// podem chamar o método Rust original sem roteador nem contexto de requisição.
fn handler(sig: &mut Signature, path: &Tokens, method: bool) -> Result<Tokens> {
    if sig.asyncness.is_none()
        || sig.unsafety.is_some()
        || sig.abi.is_some()
        || !sig.generics.params.is_empty()
        || sig.variadic.is_some()
    {
        return Err(Error::new_spanned(
            sig,
            "use async fn sem unsafe, extern ou parâmetros genéricos",
        ));
    }
    let mut dependencies = Vec::new();
    let mut extractors = Vec::new();
    let mut args = Vec::new();
    let mut capture = Tokens::new();
    let mut borrow = Tokens::new();
    for (index, arg) in sig.inputs.iter_mut().enumerate() {
        let id = format_ident!("__arg{index}");
        match arg {
            FnArg::Receiver(receiver) => {
                if !method || receiver.reference.is_none() || receiver.mutability.is_some() {
                    return Err(Error::new_spanned(
                        receiver,
                        "use &self dentro de #[controller] ou uma função sem self",
                    ));
                }
                capture = quote!(let __state = ::std::sync::Arc::clone(&__owner););
                borrow = quote!(let __state = ::std::sync::Arc::clone(&__state););
                args.push(quote!(&*__state));
            }
            FnArg::Typed(param) => {
                let ty = &param.ty;
                let Some(pos) = param.attrs.iter().position(|a| named(a, "inject")) else {
                    extractors.push(quote!(#id: #ty));
                    args.push(quote!(#id));
                    continue;
                };
                let marker = param.attrs.remove(pos);
                if !matches!(marker.meta, Meta::Path(_))
                    || param.attrs.iter().any(|a| named(a, "inject"))
                {
                    return Err(Error::new_spanned(
                        marker,
                        "use #[inject] apenas uma vez, sem opções",
                    ));
                }
                if let Some(inner) = wrapper(ty, "Arc") {
                    dependencies.push(quote!(#id: #path::Inject<#inner>));
                    args.push(quote!(#id.0));
                } else if wrapper(ty, "Inject").is_some() {
                    dependencies.push(quote!(#id: #ty));
                    args.push(quote!(#id));
                } else {
                    return Err(Error::new_spanned(
                        ty,
                        "#[inject] requer Arc<T> ou Inject<T>",
                    ));
                }
            }
        }
    }
    let name = &sig.ident;
    let target = if method {
        quote!(Self::#name)
    } else {
        quote!(#name)
    };
    // Extratores do corpo, como Json<T>, precisam vir por último no Axum.
    Ok(quote! {{
        #capture
        move |#(#dependencies,)* #(#extractors),*| {
            #borrow
            async move { #target(#(#args),*).await }
        }
    }})
}

fn wrapper<'a>(ty: &'a Type, name: &str) -> Option<&'a Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    let PathArguments::AngleBracketed(generic) = &segment.arguments else {
        return None;
    };
    if segment.ident == name
        && generic.args.len() == 1
        && let GenericArgument::Type(inner) = generic.args.first()?
    {
        Some(inner)
    } else {
        None
    }
}

// A chave canônica detecta conflitos como GET /:id e GET /{codigo}.
fn route_path(prefix: &str, route: &LitStr) -> Result<(String, String)> {
    let suffix = route.value();
    if !suffix.starts_with('/') {
        return Err(Error::new_spanned(route, "a rota deve começar com /"));
    }
    let base = prefix.trim_end_matches('/');
    let full = if suffix == "/" && !base.is_empty() {
        base.to_owned()
    } else {
        format!("{base}{suffix}")
    };
    let invalid = || {
        Error::new_spanned(
            route,
            format!("rota inválida ou parâmetro repetido em {full}"),
        )
    };
    if full.contains(['?', '#']) || full.chars().any(char::is_whitespace) {
        return Err(invalid());
    }
    let mut names = HashSet::new();
    let mut segments = full.split('/').skip(1).peekable();
    let mut url = String::new();
    let mut shape = String::new();
    while let Some(segment) = segments.next() {
        url.push('/');
        shape.push('/');
        let variable = if let Some(key) = segment.strip_prefix(':') {
            Some(key)
        } else if segment.starts_with('*') {
            Some(segment)
        } else {
            segment.strip_prefix('{').and_then(|s| s.strip_suffix('}'))
        };
        if let Some(key) = variable {
            let name = key.strip_prefix('*').unwrap_or(key);
            if name.is_empty()
                || name.contains(['{', '}', '*', ':'])
                || !names.insert(name)
                || key.starts_with('*') && segments.peek().is_some()
            {
                return Err(invalid());
            }
            url.push_str(&format!("{{{key}}}"));
            shape.push_str(if key.starts_with('*') { "{*}" } else { "{}" });
        } else {
            if segment.contains(['{', '}']) || segment.is_empty() && segments.peek().is_some() {
                return Err(invalid());
            }
            url.push_str(segment);
            shape.push_str(segment);
        }
    }
    Ok((url, shape))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_prefix_captures_and_wildcards() {
        let (url, shape) = route_path("/org/:id/", &parse_quote!("/files/*rest")).unwrap();
        assert_eq!(url, "/org/{id}/files/{*rest}");
        assert_eq!(shape, "/org/{}/files/{*}");
        for invalid in [
            "users", "/:id", "/{id}", "/{", "/:", "/{}", "/*all/x", "/a?x=1", "/a//b",
        ] {
            assert!(
                route_path("/org/{id}", &parse_quote!(#invalid)).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn rejects_ambiguous_routes_at_compile_time() {
        for second in ["/:id", "/{id}", "/:other"] {
            let block = parse_quote! {
                impl Items {
                    #[get("/:id")]
                    async fn one() {}
                    #[get(#second)]
                    async fn two() {}
                }
            };
            let err = expand_controller(parse_quote!("/"), block).unwrap_err();
            assert!(err.to_string().contains("rota repetida"));
        }
    }

    #[test]
    fn rejects_invalid_signatures_and_injection_markers() {
        let signatures: [Signature; 7] = [
            parse_quote!(fn sync()),
            parse_quote!(async fn by_value(self)),
            parse_quote!(async fn mutable(&mut self)),
            parse_quote!(async fn generic<T>()),
            parse_quote!(async fn not_shared(#[inject] n: usize)),
            parse_quote!(async fn options(#[inject(x)] svc: Arc<S>)),
            parse_quote!(async fn repeated(#[inject] #[inject] svc: Arc<S>)),
        ];
        for mut sig in signatures {
            assert!(handler(&mut sig, &quote!(::arara), true).is_err());
        }
    }
}
