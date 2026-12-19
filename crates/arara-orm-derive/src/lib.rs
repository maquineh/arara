//! Gera o mapeamento de structs para o Arara ORM.
#![forbid(unsafe_code)]

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote, quote_spanned};
use std::collections::{HashMap, HashSet};
use syn::{
    Attribute, Data, DeriveInput, Error, Fields, Ident, LitStr, Path, Result, ext::IdentExt,
    parse_macro_input, parse_quote, spanned::Spanned,
};

/// Mapeia uma struct de campos nomeados para uma tabela ou `schema.tabela`.
///
/// Use `#[arara(table = "produtos")]` na struct. O campo Rust `id` é a chave
/// implícita. Para outra chave, marque um campo com `#[arara(primary_key)]`.
/// A opção `generated` indica uma chave i64 gerada pelo banco. Campos com
/// `#[arara(column = "nome_sql")]` usam outro nome, e `#[arara(skip)]` usa
/// `Default` ao carregar campos que não pertencem à tabela.
///
/// Marque um campo `Option<NaiveDateTime>` com `#[arara(soft_delete)]` para
/// exclusão lógica. `#[arara(table = "itens", hooks)]` ativa o trait `Hooks`.
/// Para cada campo persistido com nome Rust ASCII e sem colisão de caixa,
/// gera uma constante `COL_CAMPO` que contém o nome SQL da coluna.
/// Ao importar pelo framework, indique `#[arara(crate_path = "arara::orm")]`.
#[proc_macro_derive(Model, attributes(arara))]
pub fn model(tokens: TokenStream) -> TokenStream {
    expand(parse_macro_input!(tokens as DeriveInput))
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

// Identificadores não delimitados, portáveis entre os dois dialetos.
fn valid_segment(name: &str) -> bool {
    name.len() <= 63
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

fn config(model: &Ident, attrs: &[Attribute]) -> Result<(LitStr, Path, bool)> {
    let mut table = None;
    let mut path = None;
    let mut hooks = false;
    for attr in attrs.iter().filter(|a| a.path().is_ident("arara")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("table") {
                if table.is_some() {
                    return Err(meta.error("table repetido"));
                }
                let name: LitStr = meta.value()?.parse()?;
                let value = name.value();
                if value.split('.').count() > 2 || !value.split('.').all(valid_segment) {
                    return Err(Error::new(
                        name.span(),
                        "esperado tabela ou schema.tabela com identificadores SQL simples",
                    ));
                }
                table = Some(name);
            } else if meta.path.is_ident("crate_path") {
                if path.is_some() {
                    return Err(meta.error("crate_path repetido"));
                }
                let value: LitStr = meta.value()?.parse()?;
                let parsed = value.parse::<Path>()?;
                if parsed.segments.iter().any(|s| !s.arguments.is_empty()) {
                    return Err(Error::new(
                        value.span(),
                        "crate_path deve indicar um módulo",
                    ));
                }
                path = Some(parsed);
            } else if meta.path.is_ident("hooks") {
                if hooks {
                    return Err(meta.error("hooks repetido"));
                }
                hooks = true;
            } else {
                return Err(
                    meta.error("opção de struct desconhecida, use table, hooks ou crate_path")
                );
            }
            Ok(())
        })?;
    }
    let table =
        table.ok_or_else(|| Error::new(model.span(), "informe #[arara(table = \"tabela\")]"))?;
    Ok((
        table,
        path.unwrap_or_else(|| parse_quote!(::arara_orm)),
        hooks,
    ))
}

#[derive(Default)]
struct Options {
    column: Option<LitStr>,
    primary_key: bool,
    generated: bool,
    skip: bool,
    soft_delete: bool,
}

impl Options {
    fn parse(attrs: &[Attribute], name: &Ident) -> Result<Self> {
        let mut opts = Self::default();
        for attr in attrs.iter().filter(|a| a.path().is_ident("arara")) {
            attr.parse_nested_meta(|meta| {
                if meta.path.is_ident("column") {
                    if opts.column.is_some() {
                        return Err(meta.error("column repetido"));
                    }
                    opts.column = Some(meta.value()?.parse()?);
                    return Ok(());
                }
                let flag = if meta.path.is_ident("primary_key") {
                    &mut opts.primary_key
                } else if meta.path.is_ident("generated") {
                    &mut opts.generated
                } else if meta.path.is_ident("skip") {
                    &mut opts.skip
                } else if meta.path.is_ident("soft_delete") {
                    &mut opts.soft_delete
                } else {
                    return Err(meta.error(
                        "opção de campo desconhecida, use column, primary_key, generated, soft_delete ou skip",
                    ));
                };
                if *flag {
                    return Err(meta.error("opção de campo repetida"));
                }
                *flag = true;
                Ok(())
            })?;
        }
        if opts.skip
            && (opts.column.is_some() || opts.primary_key || opts.generated || opts.soft_delete)
        {
            return Err(Error::new(
                name.span(),
                "skip é incompatível com opções de persistência",
            ));
        }
        Ok(opts)
    }
}

fn expand(input: DeriveInput) -> Result<Tokens> {
    let model = &input.ident;
    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        return Err(Error::new_spanned(
            &input.generics,
            "Model requer uma struct sem parâmetros genéricos",
        ));
    }
    let fields = match &input.data {
        Data::Struct(data) if matches!(data.fields, Fields::Named(_)) => &data.fields,
        _ => {
            return Err(Error::new(
                model.span(),
                "Model requer uma struct com campos nomeados",
            ));
        }
    };
    let (table, orm, hooks) = config(model, &input.attrs)?;
    let mut soft_delete = None;
    let mut explicit = None;
    let mut implicit = None;
    let mut columns = Vec::new();
    let mut column_names = HashSet::new();
    let mut constant_counts = HashMap::new();
    let mut init = Vec::new();
    for field in fields {
        let name = field.ident.as_ref().expect("campo nomeado");
        let attrs = Options::parse(&field.attrs, name)?;
        if attrs.skip {
            init.push(quote!(#name: ::core::default::Default::default()));
            continue;
        }
        let rust_name = name.unraw().to_string();
        let column = attrs
            .column
            .unwrap_or_else(|| LitStr::new(&rust_name, name.span()));
        if !valid_segment(&column.value()) {
            return Err(Error::new(
                column.span(),
                "identificador inválido para coluna SQL",
            ));
        }
        if !column_names.insert(column.value().to_ascii_lowercase()) {
            return Err(Error::new(column.span(), "coluna SQL duplicada"));
        }
        let index = columns.len();
        if attrs.soft_delete && soft_delete.replace(index).is_some() {
            return Err(Error::new(
                name.span(),
                "apenas uma coluna soft_delete é permitida",
            ));
        }
        if attrs.primary_key && explicit.replace(index).is_some() {
            return Err(Error::new(
                name.span(),
                "Model permite uma única chave primária",
            ));
        }
        if rust_name == "id" {
            implicit = Some(index);
        }
        let ty = &field.ty;
        if rust_name.is_ascii() {
            *constant_counts
                .entry(rust_name.to_ascii_uppercase())
                .or_insert(0usize) += 1;
        }
        columns.push((name, ty, column, attrs.generated));
        init.push(quote!(#name: <#ty as #orm::Field>::from_value(&row[#index])?));
    }
    let pk = explicit.or(implicit).ok_or_else(|| {
        Error::new(
            model.span(),
            "informe um campo id ou marque um campo com #[arara(primary_key)]",
        )
    })?;
    let count = columns.len();
    let mut soft_check = None;
    let mut soft_meta = None;
    if let Some(i) = soft_delete {
        let (field, ty, _, _) = columns[i];
        if i == pk {
            return Err(Error::new(
                field.span(),
                "soft_delete não pode ser chave primária",
            ));
        }
        soft_check = Some(quote_spanned! {ty.span()=>
            const _: () = {
                ::core::assert!(<#ty as #orm::Field>::NULLABLE &&
                    ::core::matches!(<#ty as #orm::Field>::KIND, #orm::Kind::Timestamp),
                    "soft_delete requer Option<NaiveDateTime>");
            };
        });
        soft_meta = Some(quote! {
            const SOFT_DELETE: ::core::option::Option<usize> = ::core::option::Option::Some(#i);
        });
    }
    let hook_meta = hooks.then(|| {
        quote! {
            const HOOKS: ::core::option::Option<#orm::HookSet<Self>> =
                ::core::option::Option::Some(#orm::HookSet::<Self>::for_model());
        }
    });
    let (_, pk_ty, _, generated) = columns[pk];
    let mut associated = Vec::new();
    let mut metadata = Vec::new();
    let mut values = Vec::new();
    for (i, (name, ty, column, auto)) in columns.iter().enumerate() {
        if *auto && i != pk {
            return Err(Error::new(
                name.span(),
                "generated só pode ser usado na chave primária",
            ));
        }
        let key = name.unraw().to_string().to_ascii_uppercase();
        if constant_counts.get(&key) == Some(&1) {
            let constant = format_ident!("COL_{}", key);
            associated.push(quote!(pub const #constant: &'static str = #column;));
        }
        metadata.push(quote!(
            #orm::Column {
                name: #column,
                kind: <#ty as #orm::Field>::KIND,
                nullable: <#ty as #orm::Field>::NULLABLE,
            }
        ));
        values.push(quote!(<#ty as #orm::Field>::to_value(&self.#name)));
    }
    // Essas verificações também cobrem aliases Rust de tipos de campo.
    let check_pk = quote_spanned! {pk_ty.span()=>
        const _: () = {
            ::core::assert!(!<#pk_ty as #orm::Field>::NULLABLE, "a chave primária não pode aceitar NULL");
            ::core::assert!(!#generated || ::core::matches!(<#pk_ty as #orm::Field>::KIND, #orm::Kind::I64),
                "generated requer uma chave i64");
        };
    };
    Ok(quote! {
        #check_pk
        #soft_check
        impl #model {
            #(#associated)*
        }
        impl #orm::Model for #model {
            const TABLE: &'static str = #table;
            const COLUMNS: &'static [#orm::Column] = &[#(#metadata),*];
            const PRIMARY_KEY: usize = #pk;
            const GENERATED: bool = #generated;
            #soft_meta
            #hook_meta

            fn values(&self) -> ::std::vec::Vec<#orm::Value> {
                ::std::vec![#(#values),*]
            }

            fn from_row(row: &[#orm::Value]) -> #orm::Result<Self> {
                if row.len() != #count {
                    return ::core::result::Result::Err(#orm::Error::Decode);
                }
                ::core::result::Result::Ok(Self { #(#init),* })
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejects(source: &str, expected: &str) {
        let input = syn::parse_str(source).unwrap();
        let error = expand(input).unwrap_err().to_string();
        assert!(error.contains(expected), "{source} → {error}");
    }

    fn rejects_fields(fields: &str, expected: &str) {
        rejects(
            &format!(r#"#[arara(table = "a")] struct A {{ {fields} }}"#),
            expected,
        );
    }

    #[test]
    fn requires_a_table_and_named_fields() {
        rejects("struct A { id: i64 }", "informe #[arara(table");
        rejects("struct A(i64);", "campos nomeados");
        rejects("enum A { B }", "campos nomeados");
        rejects("struct A<T> { id: T }", "parâmetros genéricos");
        rejects(
            r#"#[arara(table="a",table="b")] struct A { id: i64 }"#,
            "table repetido",
        );
        rejects(
            r#"#[arara(table="a",bad)] struct A { id: i64 }"#,
            "opção de struct",
        );
        rejects(
            r#"#[arara(table="a",crate_path="m::<T>")] struct A { id: i64 }"#,
            "indicar um módulo",
        );
    }

    #[test]
    fn validates_identifiers_before_generating_sql() {
        for table in [
            "",
            ".t",
            "a.b.c",
            "a.",
            "t x",
            "x;select",
            "x--",
            "área",
            &"x".repeat(64),
        ] {
            rejects(
                &format!(r#"#[arara(table="{table}")] struct T {{ id: i64 }}"#),
                "identificadores SQL",
            );
        }
        rejects_fields(
            r#"#[arara(column="x.id")] id:i64"#,
            "identificador inválido",
        );
        rejects_fields(
            r#"id:i64, #[arara(column="ID")] code:i32"#,
            "coluna SQL duplicada",
        );
        rejects_fields(
            r#"#[arara(column="x", column="y")] id:i64"#,
            "column repetido",
        );
    }

    #[test]
    fn validates_soft_delete_and_hooks() {
        rejects_fields(
            "id:i64, #[arara(skip,soft_delete)] a:i64",
            "skip é incompatível",
        );
        rejects_fields("#[arara(soft_delete)] id:i64", "não pode ser chave");
        rejects_fields(
            "id:i64, #[arara(soft_delete)] a:i64, #[arara(soft_delete)] b:i64",
            "apenas uma coluna",
        );
        rejects(
            r#"#[arara(table="a",hooks,hooks)] struct A {id: i64}"#,
            "hooks repetido",
        );
    }

    #[test]
    fn validates_primary_key_and_options() {
        rejects_fields("code:i64", "informe um campo id");
        rejects_fields("#[arara(skip, primary_key)] id:i64", "skip é incompatível");
        rejects_fields(
            "#[arara(primary_key)] id:i64, #[arara(primary_key)] b:i64",
            "única chave",
        );
        rejects_fields("id:i64, #[arara(generated)] b:i64", "generated só");
        rejects_fields(
            "id:i64, #[arara(skip, skip)] b:i64",
            "opção de campo repetida",
        );
        rejects_fields(
            "id:i64, #[arara(unknown)] b:i64",
            "opção de campo desconhecida",
        );
    }
}
