use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::{
    Data, DeriveInput, Expr, Field, Fields, GenericArgument, Ident, Lit, LitStr, Path, PathArguments, Token,
    Type, parse_macro_input,
};

#[proc_macro_derive(Validate, attributes(field))]
pub fn derive_validate(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_validate(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

#[proc_macro_derive(Model, attributes(model))]
pub fn derive_model(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand_model(&input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn named_fields(input: &DeriveInput) -> syn::Result<&Punctuated<Field, Token![,]>> {
    match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) => Ok(&named.named),
            _ => Err(syn::Error::new_spanned(
                &input.ident,
                "only structs with named fields are supported",
            )),
        },
        _ => Err(syn::Error::new_spanned(
            &input.ident,
            "only structs are supported",
        )),
    }
}

fn option_inner(ty: &Type) -> Option<&Type> {
    let Type::Path(path) = ty else { return None };
    let segment = path.path.segments.last()?;
    if segment.ident != "Option" {
        return None;
    }
    let PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    match args.args.first()? {
        GenericArgument::Type(inner) => Some(inner),
        _ => None,
    }
}

enum DefaultSpec {
    None,
    Trait,
    Expr(Expr),
}

#[derive(Default)]
struct FieldSpec {
    default: Option<DefaultSpec>,
    required: bool,
    alias: Option<LitStr>,
    bounds: Vec<(&'static str, Lit)>,
    min_length: Option<Lit>,
    max_length: Option<Lit>,
    pattern: Option<LitStr>,
    choices: Option<Vec<LitStr>>,
    with: Option<Path>,
    flatten: bool,
}

struct Choices(Punctuated<LitStr, Token![,]>);

impl Parse for Choices {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        Ok(Self(Punctuated::parse_terminated(input)?))
    }
}

fn parse_field_spec(field: &Field) -> syn::Result<FieldSpec> {
    let mut spec = FieldSpec::default();
    for attr in &field.attrs {
        if !attr.path().is_ident("field") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            let key = meta.path.get_ident().map(Ident::to_string).unwrap_or_default();
            match key.as_str() {
                "default" => {
                    spec.default = Some(if meta.input.peek(Token![=]) {
                        DefaultSpec::Expr(meta.value()?.parse()?)
                    } else {
                        DefaultSpec::Trait
                    });
                }
                "required" => spec.required = true,
                "flatten" => spec.flatten = true,
                "alias" => spec.alias = Some(meta.value()?.parse()?),
                "pattern" => spec.pattern = Some(meta.value()?.parse()?),
                "with" => spec.with = Some(meta.value()?.parse()?),
                "min_length" => spec.min_length = Some(meta.value()?.parse()?),
                "max_length" => spec.max_length = Some(meta.value()?.parse()?),
                "ge" | "gt" | "le" | "lt" => {
                    let name = match key.as_str() {
                        "ge" => "ge",
                        "gt" => "gt",
                        "le" => "le",
                        _ => "lt",
                    };
                    let value: Expr = meta.value()?.parse()?;
                    spec.bounds.push((name, numeric_literal(&value)?));
                }
                "choices" => {
                    let content;
                    syn::parenthesized!(content in meta.input);
                    let parsed: Choices = content.parse()?;
                    spec.choices = Some(parsed.0.into_iter().collect());
                }
                _ => return Err(meta.error("unknown field option")),
            }
            Ok(())
        })?;
    }
    if spec.default.is_none() && !spec.required && option_inner(&field.ty).is_some() {
        spec.default = Some(DefaultSpec::None);
    }
    Ok(spec)
}

fn numeric_literal(expr: &Expr) -> syn::Result<Lit> {
    match expr {
        Expr::Lit(lit) => Ok(lit.lit.clone()),
        Expr::Unary(unary) if matches!(unary.op, syn::UnOp::Neg(_)) => {
            if let Expr::Lit(lit) = unary.expr.as_ref() {
                return Ok(match &lit.lit {
                    Lit::Int(int) => {
                        Lit::Int(syn::LitInt::new(&format!("-{}", int.base10_digits()), int.span()))
                    }
                    Lit::Float(float) => Lit::Float(syn::LitFloat::new(
                        &format!("-{}", float.base10_digits()),
                        float.span(),
                    )),
                    other => other.clone(),
                });
            }
            Err(syn::Error::new_spanned(expr, "expected a number"))
        }
        _ => Err(syn::Error::new_spanned(expr, "expected a number")),
    }
}

fn bound_tokens(lit: &Lit) -> syn::Result<TokenStream2> {
    match lit {
        Lit::Int(int) => {
            let value: i64 = int.base10_parse()?;
            Ok(quote!(::pgb_api::validate::Num::Int(#value)))
        }
        Lit::Float(float) => {
            let value: f64 = float.base10_parse()?;
            Ok(quote!(::pgb_api::validate::Num::Float(#value)))
        }
        other => Err(syn::Error::new_spanned(other, "expected a number")),
    }
}

fn length_tokens(lit: &Lit) -> syn::Result<TokenStream2> {
    match lit {
        Lit::Int(int) => {
            let value: usize = int.base10_parse()?;
            Ok(quote!(#value))
        }
        other => Err(syn::Error::new_spanned(other, "expected an integer")),
    }
}

fn field_key(field: &Field, spec: &FieldSpec) -> String {
    if let Some(alias) = &spec.alias {
        return alias.value();
    }
    let ident = field.ident.as_ref().map(Ident::to_string).unwrap_or_default();
    ident.strip_prefix("r#").unwrap_or(&ident).to_string()
}

fn expand_validate(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let fields = named_fields(input)?;

    let mut statements = Vec::new();
    let mut idents = Vec::new();
    let mut temps = Vec::new();
    for field in fields {
        let ident = field.ident.clone().expect("named field");
        let temp = format_ident!("__field_{}", ident, span = Span::mixed_site());
        let spec = parse_field_spec(field)?;
        let ty = &field.ty;

        if spec.flatten {
            statements.push(quote! {
                let #temp: ::core::option::Option<#ty> =
                    <#ty as ::pgb_api::validate::ValidateFields>::validate_fields(__object, __cx);
            });
            idents.push(ident);
            temps.push(temp);
            continue;
        }

        let key = field_key(field, &spec);
        let default = match &spec.default {
            None => quote!(::core::option::Option::None),
            Some(DefaultSpec::None) => {
                quote!(::core::option::Option::Some(|| { ::core::option::Option::None }))
            }
            Some(DefaultSpec::Trait) => {
                quote!(::core::option::Option::Some(<#ty as ::core::default::Default>::default))
            }
            Some(DefaultSpec::Expr(expr)) => quote!(::core::option::Option::Some(|| {
                <#ty as ::core::convert::From<_>>::from(#expr)
            })),
        };

        let base = if let Some(path) = &spec.with {
            quote!(#path(__value, __cx))
        } else if let Some(choices) = &spec.choices {
            quote!(<#ty as ::pgb_api::validate::FromChoices>::from_choices(__value, __cx, &[#(#choices),*]))
        } else {
            quote!(<#ty as ::pgb_api::validate::Validate>::validate(__value, __cx))
        };

        let mut checks = Vec::new();
        if let Some(lit) = &spec.min_length {
            let n = length_tokens(lit)?;
            checks.push(quote! {
                ::pgb_api::validate::Length::check_min_length(&__parsed, __value, __cx, #n)?;
            });
        }
        if let Some(lit) = &spec.max_length {
            let n = length_tokens(lit)?;
            checks.push(quote! {
                ::pgb_api::validate::Length::check_max_length(&__parsed, __value, __cx, #n)?;
            });
        }
        if let Some(pattern) = &spec.pattern {
            checks.push(quote! {
                {
                    static __PATTERN: ::std::sync::LazyLock<::pgb_api::validate::Pattern> =
                        ::std::sync::LazyLock::new(|| ::pgb_api::validate::Pattern::new(#pattern));
                    ::pgb_api::validate::Text::check_pattern(&__parsed, __value, __cx, &__PATTERN)?;
                }
            });
        }
        let order = ["le", "lt", "ge", "gt"];
        let mut bounds: Vec<_> = spec.bounds.iter().collect();
        bounds.sort_by_key(|(kind, _)| order.iter().position(|k| k == kind));
        for (kind, lit) in bounds {
            let bound = bound_tokens(lit)?;
            let kind = match *kind {
                "le" => format_ident!("Le"),
                "lt" => format_ident!("Lt"),
                "ge" => format_ident!("Ge"),
                _ => format_ident!("Gt"),
            };
            checks.push(quote! {
                ::pgb_api::validate::Numeric::check_bound(
                    &__parsed, __value, __cx, ::pgb_api::validate::Bound::#kind(#bound),
                )?;
            });
        }

        statements.push(quote! {
            let #temp: ::core::option::Option<#ty> = __cx.field(
                __object,
                #key,
                #default,
                |__value: &::serde_json::Value, __cx: &mut ::pgb_api::validate::Cx| {
                    let __parsed: #ty = #base?;
                    #(#checks)*
                    ::core::option::Option::Some(__parsed)
                },
            );
        });
        idents.push(ident);
        temps.push(temp);
    }

    Ok(quote! {
        impl #impl_generics ::pgb_api::validate::ValidateFields for #name #ty_generics #where_clause {
            fn validate_fields(
                __object: &::serde_json::Map<::std::string::String, ::serde_json::Value>,
                __cx: &mut ::pgb_api::validate::Cx,
            ) -> ::core::option::Option<Self> {
                #(#statements)*
                ::core::option::Option::Some(Self { #(#idents: #temps?,)* })
            }
        }

        impl #impl_generics ::pgb_api::validate::Validate for #name #ty_generics #where_clause {
            fn validate(
                __value: &::serde_json::Value,
                __cx: &mut ::pgb_api::validate::Cx,
            ) -> ::core::option::Option<Self> {
                ::pgb_api::validate::validate_model::<Self>(__value, __cx)
            }
        }
    })
}

fn expand_model(input: &DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let (impl_generics, ty_generics, where_clause) = input.generics.split_for_impl();
    let fields = named_fields(input)?;

    let mut inits = Vec::new();
    let mut has_ok = false;
    let mut has_error = false;
    for field in fields {
        let ident = field.ident.clone().expect("named field");
        let ty = &field.ty;
        if ident == "ok" {
            has_ok = true;
        }
        if ident == "error" {
            has_error = true;
        }
        let mut default: Option<Expr> = None;
        for attr in &field.attrs {
            if !attr.path().is_ident("model") {
                continue;
            }
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("default") {
                    default = Some(meta.value()?.parse()?);
                    Ok(())
                } else {
                    Err(meta.error("unknown model option"))
                }
            })?;
        }
        inits.push(match default {
            Some(expr) => quote!(#ident: <#ty as ::core::convert::From<_>>::from(#expr)),
            None => quote!(#ident: <#ty as ::core::default::Default>::default()),
        });
    }

    let failure = if has_ok && has_error {
        quote! {
            impl #impl_generics ::pgb_api::response::Failure for #name #ty_generics #where_clause {
                fn failure(error: impl ::core::convert::Into<::std::string::String>) -> Self {
                    let mut value = <Self as ::core::default::Default>::default();
                    value.ok = false;
                    value.error = ::core::convert::From::from(
                        ::core::convert::Into::<::std::string::String>::into(error),
                    );
                    value
                }
            }
        }
    } else {
        quote!()
    };

    Ok(quote! {
        impl #impl_generics ::core::default::Default for #name #ty_generics #where_clause {
            fn default() -> Self {
                Self { #(#inits,)* }
            }
        }
        #failure
    })
}
