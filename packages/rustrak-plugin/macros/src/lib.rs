//! The macros of `rustrak-plugin`. Each one keeps the item it annotates as
//! written and registers it, so the plugin's manifest is its code.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};

use syn::{Expr, FnArg, Ident, ItemFn, LitStr, Token, Type};

/// `key = value` pairs and bare flags, in any order.
struct Args {
    path: Option<LitStr>,
    flags: Vec<Ident>,
    pairs: Vec<(Ident, Expr)>,
}

impl Parse for Args {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut args = Args {
            path: None,
            flags: vec![],
            pairs: vec![],
        };
        if input.peek(LitStr) {
            args.path = Some(input.parse()?);
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        while !input.is_empty() {
            let name: Ident = input.parse()?;
            if input.peek(Token![=]) {
                input.parse::<Token![=]>()?;
                args.pairs.push((name, input.parse()?));
            } else {
                args.flags.push(name);
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(args)
    }
}

impl Args {
    fn pair(&self, name: &str) -> Option<&Expr> {
        self.pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v)
    }

    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }

    fn only(&self, flags: &[&str], pairs: &[&str]) -> syn::Result<()> {
        if let Some(f) = self
            .flags
            .iter()
            .find(|f| !flags.contains(&f.to_string().as_str()))
        {
            return Err(syn::Error::new(f.span(), format!("unknown option `{f}`")));
        }
        if let Some((k, _)) = self
            .pairs
            .iter()
            .find(|(k, _)| !pairs.contains(&k.to_string().as_str()))
        {
            return Err(syn::Error::new(k.span(), format!("unknown option `{k}`")));
        }
        Ok(())
    }
}

/// Where `file` is under the plugin's own `src/server/`, measured from the
/// crate's root: the folders the crate itself sits in say nothing.
fn under_server(file: &std::path::Path, root: &std::path::Path) -> Option<String> {
    use std::path::Component;
    let full = if file.is_absolute() {
        file.to_path_buf()
    } else {
        root.join(file)
    };
    let mut clean = std::path::PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    let rel = clean.strip_prefix(root).ok()?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    rel.strip_prefix("src/server/").map(str::to_string)
}

/// The call site's place under `src/server/`, if it is there.
fn call_site_under_server() -> Option<String> {
    let file = proc_macro::Span::call_site().local_file()?;
    let root = std::env::var_os("CARGO_MANIFEST_DIR")?;
    under_server(&file, std::path::Path::new(&root))
}

/// A route lives in `src/server/routes/` and a task in `src/server/tasks/`,
/// so every plugin reads the same. Only checked inside `src/server/`: tests
/// and examples elsewhere are free.
fn placed(what: &str, folder: &str) -> syn::Result<()> {
    match call_site_under_server() {
        Some(at) if !at.starts_with(&format!("{folder}/")) => Err(syn::Error::new(
            Span::call_site(),
            format!("a {what} goes in src/server/{folder}/ (this is src/server/{at})"),
        )),
        _ => Ok(()),
    }
}

fn expand(result: syn::Result<Tokens>) -> TokenStream {
    result.unwrap_or_else(syn::Error::into_compile_error).into()
}

fn is_ctx(ty: &Type) -> bool {
    match ty {
        Type::Reference(r) => match &*r.elem {
            Type::Path(p) => p.path.segments.last().is_some_and(|s| s.ident == "Ctx"),
            _ => false,
        },
        _ => false,
    }
}

/// Builds each argument of `func` from the `ctx` in scope: `&Ctx` as it
/// is, the rest through `FromCtx`. One that fails returns `fail(error)`.
fn arguments(
    func: &ItemFn,
    what: &str,
    fail: impl Fn(Tokens) -> Tokens,
) -> syn::Result<(Vec<Tokens>, Vec<Tokens>)> {
    let mut extract = vec![];
    let mut call = vec![];
    for (i, input) in func.sig.inputs.iter().enumerate() {
        let FnArg::Typed(arg) = input else {
            return Err(syn::Error::new_spanned(
                input,
                format!("{what} is a free function"),
            ));
        };
        if is_ctx(&arg.ty) {
            call.push(quote! { ctx });
        } else {
            let var = format_ident!("__arg{}", i);
            let ty = &arg.ty;
            let failed = fail(quote! { e });
            extract.push(quote! {
                let #var = match <#ty as ::rustrak_plugin::__private::FromCtx>::from_ctx(ctx) {
                    ::core::result::Result::Ok(v) => v,
                    ::core::result::Result::Err(e) => return #failed,
                };
            });
            call.push(quote! { #var });
        }
    }
    Ok((extract, call))
}

fn route(method: &str, attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as Args);
    let func = syn::parse_macro_input!(item as ItemFn);
    expand(route_impl(method, &args, &func).map(|t| quote! { #func #t }))
}

fn route_impl(method: &str, args: &Args, func: &ItemFn) -> syn::Result<Tokens> {
    placed("route", "routes")?;
    args.only(&["public", "instance"], &["requires", "mcp"])?;
    let path = args.path.as_ref().ok_or_else(|| {
        syn::Error::new(
            Span::call_site(),
            "the route's path comes first: #[get(\"/stats\")]",
        )
    })?;
    let p = path.value();
    // The path goes into the route's JSON line as it is: nothing to escape.
    if !p.starts_with('/')
        || p.contains(['{', '}', '?', '#', '"', '\\'])
        || p.contains(char::is_control)
    {
        return Err(syn::Error::new(
            path.span(),
            "a path starts with / and has no placeholders",
        ));
    }
    let (public, instance) = (args.flag("public"), args.flag("instance"));
    if public && instance {
        return Err(syn::Error::new(
            Span::call_site(),
            "a public route belongs to a project, not the instance",
        ));
    }
    // `requires` is a const expression (`Perm::X.read()`), so it joins the
    // route's line at compile time.
    let requires = match args.pair("requires") {
        Some(e) if public => {
            return Err(syn::Error::new_spanned(
                e,
                "a public route has no user to check",
            ));
        }
        Some(e) => quote! { "\"", #e, "\"" },
        None => quote! { "null" },
    };
    let mcp = match args.pair("mcp") {
        None => quote! {},
        Some(e) => mcp(method, public, args.pair("requires").is_some(), e, func)?,
    };
    let head = format!(
        "{{\"method\":\"{method}\",\"path\":\"{p}\",\"auth\":\"{}\",\"scope\":\"{}\",\"requires\":",
        if public { "public" } else { "user" },
        if instance { "instance" } else { "project" },
    );

    let name = &func.sig.ident;
    let handler = format_ident!("__rustrak_route_{}", name);
    let (extract, call) = arguments(func, "a route", |e| {
        quote! { ::rustrak_plugin::IntoResponse::into_response(#e) }
    })?;
    Ok(quote! {
        #[doc(hidden)]
        fn #handler(ctx: &::rustrak_plugin::Ctx) -> ::rustrak_plugin::__private::Response {
            #(#extract)*
            ::rustrak_plugin::IntoResponse::into_response(#name(#(#call),*))
        }
        ::rustrak_plugin::__private::inventory::submit! {
            ::rustrak_plugin::__private::RouteDef {
                method: #method,
                path: #path,
                handler: #handler,
            }
        }
        const _: () = {
            // Evaluated in every build, so `requires` is checked (and its
            // `Perm` used) in the plugin's native unit tests too.
            #[allow(dead_code)]
            const PARTS: &[&str] = &[#head, #requires, #mcp "}\n"];
            #[allow(dead_code)]
            const LEN: usize = ::rustrak_plugin::__private::joined_len(PARTS);
            // The section is the component's: a native build has none.
            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "rustrak:routes")]
            #[used]
            static ROUTE: [u8; LEN] = ::rustrak_plugin::__private::joined::<LEN>(PARTS);
        };
    })
}

/// The parts of the route's line that make it an MCP tool: its name is the
/// function's, its arguments the `Json<T>` body's fields.
fn mcp(method: &str, public: bool, requires: bool, e: &Expr, func: &ItemFn) -> syn::Result<Tokens> {
    let description = match e {
        Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(s),
            ..
        }) if !s.value().trim().is_empty() => s.value(),
        _ => {
            return Err(syn::Error::new_spanned(
                e,
                "what the tool does, for the model: mcp = \"Search this project's reports\"",
            ));
        }
    };
    if method != "POST" || public || !requires {
        return Err(syn::Error::new_spanned(
            e,
            "an MCP tool is a POST route that requires a permission",
        ));
    }
    // The tool's arguments arrive as the body; a query string never does.
    if let Some(arg) = func.sig.inputs.iter().find(|input| {
        matches!(input, FnArg::Typed(arg) if matches!(&*arg.ty, Type::Path(p)
            if p.path.segments.last().is_some_and(|s| s.ident == "Query")))
    }) {
        return Err(syn::Error::new_spanned(
            arg,
            "an MCP tool's arguments are its Json body: it has no query string",
        ));
    }
    let schema = match func.sig.inputs.iter().find_map(|input| match input {
        FnArg::Typed(arg) => json_body(&arg.ty),
        _ => None,
    }) {
        Some(ty) => quote! { <#ty as ::rustrak_plugin::ToolInput>::SCHEMA },
        None => quote! { "\"type\":\"object\",\"properties\":{}" },
    };
    let head = format!(
        ",\"mcp\":{{\"name\":\"{}\",\"description\":{},\"input_schema\":{{",
        func.sig.ident,
        json_string(&description),
    );
    Ok(quote! { #head, #schema, "}}", })
}

/// `T` of a `Json<T>` argument.
fn json_body(ty: &Type) -> Option<&Type> {
    let Type::Path(p) = ty else { return None };
    let last = p.path.segments.last()?;
    if last.ident != "Json" {
        return None;
    }
    match &last.arguments {
        syn::PathArguments::AngleBracketed(a) => a.args.iter().find_map(|a| match a {
            syn::GenericArgument::Type(t) => Some(t),
            _ => None,
        }),
        _ => None,
    }
}

/// `s` as a JSON string, quotes included.
fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The type inside `Option<T>` or `Vec<T>`, by the name it is written with.
fn inner<'a>(ty: &'a Type, name: &str) -> Option<&'a Type> {
    let Type::Path(p) = ty else { return None };
    let last = p.path.segments.last()?;
    if last.ident != name {
        return None;
    }
    match &last.arguments {
        syn::PathArguments::AngleBracketed(a) if a.args.len() == 1 => match &a.args[0] {
            syn::GenericArgument::Type(t) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

/// A field's schema, as parts to join: `Option` and `Vec` unwrapped here,
/// since a generic impl cannot join strings in a const.
fn field_schema(ty: &Type) -> Tokens {
    // An `Option` field is one left out; anywhere else, such as an array's
    // item, it is a value that may be null.
    if let Some(t) = inner(ty, "Option") {
        let schema = field_schema(t);
        return quote! { "\"anyOf\":[{", #schema "},{\"type\":\"null\"}]", };
    }
    if let Some(t) = inner(ty, "Vec") {
        let items = field_schema(t);
        return quote! { "\"type\":\"array\",\"items\":{", #items "}", };
    }
    quote! { <#ty as ::rustrak_plugin::__private::Schema>::SCHEMA, }
}

/// The text of the `///` comments in `attrs`, one line of it.
fn doc(attrs: &[syn::Attribute]) -> Option<String> {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(syn::MetaNameValue {
                value:
                    Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }),
                ..
            }) => Some(s.value().trim().to_string()),
            _ => None,
        })
        .filter(|l| !l.is_empty())
        .collect();
    (!lines.is_empty()).then(|| lines.join(" "))
}

/// Calls `each` with every `#[serde(..)]` option in `attrs`.
fn serde_options(
    attrs: &[syn::Attribute],
    mut each: impl FnMut(&syn::meta::ParseNestedMeta) -> syn::Result<()>,
) -> syn::Result<()> {
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| each(&meta))?;
    }
    Ok(())
}

fn unsupported(meta: &syn::meta::ParseNestedMeta) -> syn::Error {
    meta.error(
        "ToolInput reads serde's rename, rename_all, default and deny_unknown_fields, nothing else",
    )
}

/// `#[derive(ToolInput)]`, beside `Deserialize`: the struct becomes the
/// arguments of the MCP tool whose route takes it as `Json<T>`.
#[proc_macro_derive(ToolInput)]
pub fn tool_input(item: TokenStream) -> TokenStream {
    let input = syn::parse_macro_input!(item as syn::DeriveInput);
    expand(tool_input_impl(&input))
}

fn tool_input_impl(input: &syn::DeriveInput) -> syn::Result<Tokens> {
    let shape = "ToolInput is a struct with named fields and no generics";
    let syn::Data::Struct(data) = &input.data else {
        return Err(syn::Error::new_spanned(&input.ident, shape));
    };
    let syn::Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new_spanned(&input.ident, shape));
    };
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, shape));
    }
    let (mut camel, mut closed) = (false, false);
    serde_options(&input.attrs, |meta| {
        if meta.path.is_ident("deny_unknown_fields") {
            closed = true;
        } else if meta.path.is_ident("rename_all") {
            let case: LitStr = meta.value()?.parse()?;
            match case.value().as_str() {
                "camelCase" => camel = true,
                "snake_case" => {}
                _ => {
                    return Err(
                        meta.error("ToolInput knows rename_all = \"camelCase\" or \"snake_case\"")
                    );
                }
            }
        } else if !meta.path.is_ident("crate") {
            return Err(unsupported(meta));
        } else {
            let _: LitStr = meta.value()?.parse()?;
        }
        Ok(())
    })?;
    let mut properties = vec![];
    let mut required = vec![];
    for field in &fields.named {
        let ident = field.ident.as_ref().expect("named");
        let mut name = ident.to_string().trim_start_matches("r#").to_string();
        if camel {
            // As serde does it: PascalCase, then the first letter lowered.
            let mut up = true;
            let pascal: String = name
                .chars()
                .filter_map(|c| match c {
                    '_' => {
                        up = true;
                        None
                    }
                    c if up => {
                        up = false;
                        Some(c.to_ascii_uppercase())
                    }
                    c => Some(c),
                })
                .collect();
            let mut chars = pascal.chars();
            name = chars
                .next()
                .map(|c| c.to_ascii_lowercase().to_string() + chars.as_str())
                .unwrap_or_default();
        }
        let mut optional = inner(&field.ty, "Option").is_some();
        serde_options(&field.attrs, |meta| {
            if meta.path.is_ident("rename") {
                name = meta.value()?.parse::<LitStr>()?.value();
            } else if meta.path.is_ident("default") {
                optional = true;
                if meta.input.peek(Token![=]) {
                    let _: LitStr = meta.value()?.parse()?;
                }
            } else {
                return Err(unsupported(meta));
            }
            Ok(())
        })?;
        let schema = field_schema(inner(&field.ty, "Option").unwrap_or(&field.ty));
        let open = format!(
            "{}{}:{{",
            if properties.is_empty() { "" } else { "," },
            json_string(&name)
        );
        properties.push(match doc(&field.attrs) {
            Some(d) => {
                let d = format!("\"description\":{}", json_string(&d));
                quote! {
                    #open, #d,
                    ::rustrak_plugin::__private::sep(::rustrak_plugin::__joined_str!(#schema)),
                    #schema "}",
                }
            }
            None => quote! { #open, #schema "}", },
        });
        if !optional {
            required.push(json_string(&name));
        }
    }
    let tail = format!(
        "}},\"required\":[{}]{}",
        required.join(","),
        if closed {
            ",\"additionalProperties\":false"
        } else {
            ""
        }
    );
    let ident = &input.ident;
    Ok(quote! {
        impl ::rustrak_plugin::ToolInput for #ident {
            const SCHEMA: &'static str = ::rustrak_plugin::__joined_str!(
                "\"type\":\"object\",\"properties\":{",
                #(#properties)*
                #tail
            );
        }
    })
}

/// `#[get("/path")]`, with `public` (by the project's DSN key), `instance`
/// (not tied to a project) or `requires = Perm::X.read()`. `#[post]` also
/// takes `mcp = "What it does"`, which offers the route to MCP clients as a
/// tool: see `ToolInput`.
#[proc_macro_attribute]
pub fn get(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("GET", attr, item)
}

/// See [`get`].
#[proc_macro_attribute]
pub fn post(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("POST", attr, item)
}

/// See [`get`].
#[proc_macro_attribute]
pub fn put(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("PUT", attr, item)
}

/// See [`get`].
#[proc_macro_attribute]
pub fn patch(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("PATCH", attr, item)
}

/// See [`get`].
#[proc_macro_attribute]
pub fn delete(attr: TokenStream, item: TokenStream) -> TokenStream {
    route("DELETE", attr, item)
}

/// `#[task("*/5 * * * *")]`: runs the function on a five-field crontab, read
/// in UTC. `#[task(setting = "schedule")]` reads the crontab from one of the
/// plugin's instance text settings instead, which the admin changes. It
/// takes `&Ctx` (or nothing) and returns `Result<()>`.
#[proc_macro_attribute]
pub fn task(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as Args);
    let func = syn::parse_macro_input!(item as ItemFn);
    expand(task_impl(&args, &func).map(|t| quote! { #func #t }))
}

fn task_impl(args: &Args, func: &ItemFn) -> syn::Result<Tokens> {
    placed("task", "tasks")?;
    args.only(&[], &["setting"])?;
    // Rustrak parses either at install; here each only has to fit the JSON
    // line.
    let fits =
        |s: &str| !(s.trim().is_empty() || s.contains(['"', '\\']) || s.contains(char::is_control));
    let when = match (&args.path, args.pair("setting")) {
        (Some(cron), None) => {
            let c = cron.value();
            if !fits(&c) {
                return Err(syn::Error::new(
                    cron.span(),
                    "a crontab such as \"*/5 * * * *\"",
                ));
            }
            format!("\"cron\":\"{c}\"")
        }
        (
            None,
            Some(Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(key),
                ..
            })),
        ) if fits(&key.value()) => {
            format!("\"setting\":\"{}\"", key.value())
        }
        (None, Some(e)) => {
            return Err(syn::Error::new_spanned(
                e,
                "the key of a setting: setting = \"schedule\"",
            ));
        }
        _ => {
            return Err(syn::Error::new(
                Span::call_site(),
                "a crontab, #[task(\"*/5 * * * *\")], or a setting holding one, #[task(setting = \"schedule\")]",
            ));
        }
    };
    let name = &func.sig.ident;
    let call = match func.sig.inputs.len() {
        0 => quote! { #name() },
        1 if matches!(&func.sig.inputs[0], FnArg::Typed(a) if is_ctx(&a.ty)) => {
            quote! { #name(ctx) }
        }
        _ => {
            return Err(syn::Error::new_spanned(
                &func.sig.inputs,
                "a task takes `&Ctx` or nothing",
            ));
        }
    };
    let runner = format_ident!("__rustrak_task_{}", name);
    let line = format!("{{\"name\":\"{name}\",{when}}}\n");
    let len = line.len();
    Ok(quote! {
        #[doc(hidden)]
        fn #runner(ctx: &::rustrak_plugin::Ctx) -> ::rustrak_plugin::Result<()> {
            let _ = ctx;
            #call
        }
        ::rustrak_plugin::__private::inventory::submit! {
            ::rustrak_plugin::__private::TaskDef {
                name: ::core::stringify!(#name),
                run: #runner,
            }
        }
        const _: () = {
            // The section is the component's: a native build has none.
            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "rustrak:tasks")]
            #[used]
            static TASK: [u8; #len] = ::rustrak_plugin::__private::joined::<#len>(&[#line]);
        };
    })
}

/// `#[job]`: a function Rustrak runs after `ctx.enqueue("name", &payload)`,
/// in the project it was queued from. It takes `&Ctx` and `Json<T>` (the
/// payload), in any order, and returns `Result<()>`.
#[proc_macro_attribute]
pub fn job(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as Args);
    let func = syn::parse_macro_input!(item as ItemFn);
    expand(job_impl(&args, &func).map(|t| quote! { #func #t }))
}

fn job_impl(args: &Args, func: &ItemFn) -> syn::Result<Tokens> {
    placed("job", "jobs")?;
    args.only(&[], &[])?;
    if let Some(p) = &args.path {
        return Err(syn::Error::new(
            p.span(),
            "a job is named after its function: #[job]",
        ));
    }
    let name = &func.sig.ident;
    let runner = format_ident!("__rustrak_job_{}", name);
    let (extract, call) = arguments(func, "a job", |e| {
        quote! { ::core::result::Result::Err(#e) }
    })?;
    let line = format!("{{\"name\":\"{name}\"}}\n");
    let len = line.len();
    Ok(quote! {
        #[doc(hidden)]
        fn #runner(ctx: &::rustrak_plugin::Ctx) -> ::rustrak_plugin::Result<()> {
            let _ = ctx;
            #(#extract)*
            #name(#(#call),*)
        }
        ::rustrak_plugin::__private::inventory::submit! {
            ::rustrak_plugin::__private::JobDef {
                name: ::core::stringify!(#name),
                run: #runner,
            }
        }
        const _: () = {
            // The section is the component's: a native build has none.
            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "rustrak:jobs")]
            #[used]
            static JOB: [u8; #len] = ::rustrak_plugin::__private::joined::<#len>(&[#line]);
        };
    })
}

/// The core events a plugin can subscribe to, and the version of their
/// data this SDK reads.
const EVENT_KINDS: &[&str] = &[
    "issue.created",
    "issue.unresolved",
    "release.created",
    "monitor.failed",
];
const EVENT_VERSION: u32 = 1;

/// `#[on_event("issue.created")]`: a function Rustrak calls when that
/// happens in a project the plugin is active in. It takes `&Ctx` and
/// `Json<T>` (the event's data, `rustrak_plugin::events`) or `Body`, in any
/// order, and returns `Result<()>`; an error has the event delivered again.
#[proc_macro_attribute]
pub fn on_event(attr: TokenStream, item: TokenStream) -> TokenStream {
    let args = syn::parse_macro_input!(attr as Args);
    let func = syn::parse_macro_input!(item as ItemFn);
    expand(on_event_impl(&args, &func).map(|t| quote! { #func #t }))
}

fn on_event_impl(args: &Args, func: &ItemFn) -> syn::Result<Tokens> {
    placed("event handler", "events")?;
    args.only(&[], &[])?;
    let kind = args.path.as_ref().ok_or_else(|| {
        syn::Error::new(
            Span::call_site(),
            "the event comes first: #[on_event(\"issue.created\")]",
        )
    })?;
    let k = kind.value();
    if !EVENT_KINDS.contains(&k.as_str()) {
        return Err(syn::Error::new(
            kind.span(),
            format!("no event {k:?}: one of {}", EVENT_KINDS.join(", ")),
        ));
    }
    let name = &func.sig.ident;
    let runner = format_ident!("__rustrak_event_{}", name);
    let (extract, call) = arguments(func, "an event handler", |e| {
        quote! { ::core::result::Result::Err(#e) }
    })?;
    let line = format!("{{\"kind\":\"{k}\",\"version\":{EVENT_VERSION}}}\n");
    let len = line.len();
    Ok(quote! {
        #[doc(hidden)]
        fn #runner(ctx: &::rustrak_plugin::Ctx) -> ::rustrak_plugin::Result<()> {
            let _ = ctx;
            #(#extract)*
            #name(#(#call),*)
        }
        ::rustrak_plugin::__private::inventory::submit! {
            ::rustrak_plugin::__private::EventDef {
                kind: #kind,
                run: #runner,
            }
        }
        const _: () = {
            // The section is the component's: a native build has none.
            #[cfg(target_arch = "wasm32")]
            #[unsafe(link_section = "rustrak:events")]
            #[used]
            static EVENT: [u8; #len] = ::rustrak_plugin::__private::joined::<#len>(&[#line]);
        };
    })
}

#[cfg(test)]
mod tests {
    use super::under_server;
    use std::path::Path;

    #[test]
    fn a_file_is_placed_by_its_path_in_the_crate_not_on_disk() {
        let root = Path::new("/work/apps/server/tests/fixtures/hello-plugin");
        // The crate itself sits under a folder named `server`: that is not
        // the plugin's server/.
        assert_eq!(under_server(Path::new(".rustrak/plugin.rs"), root), None);
        assert_eq!(
            under_server(Path::new(".rustrak/../src/server/routes/hits.rs"), root),
            Some("routes/hits.rs".to_string())
        );
        assert_eq!(
            under_server(&root.join("src/server/models/hit.rs"), root),
            Some("models/hit.rs".to_string())
        );
        assert_eq!(under_server(Path::new("tests/ui/route.rs"), root), None);
    }
}
