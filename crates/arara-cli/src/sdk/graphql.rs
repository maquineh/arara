use super::{TRANSPORT, check_method, check_size, quote};
use crate::Result;
use async_graphql_parser::{
    Positioned, parse_schema,
    types::{
        BaseType, FieldDefinition, InputValueDefinition, Type, TypeKind, TypeSystemDefinition,
    },
};
use async_graphql_value::Name;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

type Types = BTreeMap<Name, TypeKind>;

fn ts_type(ty: &Type, types: &Types, input: bool) -> Result<String> {
    let name = match &ty.base {
        BaseType::List(inner) => format!("Array<{}>", ts_type(inner, types, input)?),
        BaseType::Named(name) => match name.as_str() {
            "Int" | "Float" => "number".into(),
            "Boolean" => "boolean".into(),
            "ID" | "Long" | "String" => "string".into(),
            _ => {
                let kind = types
                    .get(name)
                    .ok_or_else(|| format!("tipo não declarado: {name}"))?;
                if matches!(kind, TypeKind::Object(_)) && input
                    || matches!(kind, TypeKind::InputObject(_)) && !input
                {
                    return Err(format!("posição inválida para {name}").into());
                }
                format!("Types[{}]", quote(name))
            }
        },
    };
    Ok(if ty.nullable {
        format!("{name} | null")
    } else {
        name
    })
}

fn input_type(args: &[Positioned<InputValueDefinition>], types: &Types) -> Result<(String, bool)> {
    let mut optional = true;
    let mut fields = String::new();
    let mut seen = BTreeSet::new();
    for arg in args {
        let arg = &arg.node;
        let name = &arg.name.node;
        if !seen.insert(name) {
            return Err(format!("entrada duplicada: {name}").into());
        }
        let required = !arg.ty.node.nullable && arg.default_value.is_none();
        let marker = if required { "" } else { "?" };
        optional &= !required;
        write!(
            fields,
            " {}{marker}: {};",
            quote(name),
            ts_type(&arg.ty.node, types, true)?
        )?;
    }
    let ty = if fields.is_empty() {
        "Record<string, never>".into()
    } else {
        format!("{{{fields} }}")
    };
    Ok((ty, optional))
}

fn model(name: &Name, kind: &TypeKind, types: &Types) -> Result<String> {
    match kind {
        TypeKind::Scalar if name == "Long" => Ok("string".into()),
        TypeKind::Scalar => Ok("unknown".into()),
        TypeKind::Enum(en) if !en.values.is_empty() => Ok(en
            .values
            .iter()
            .map(|v| quote(&v.node.value.node))
            .collect::<Vec<_>>()
            .join(" | ")),
        TypeKind::InputObject(obj) => Ok(input_type(&obj.fields, types)?.0),
        TypeKind::Object(obj) if !obj.fields.is_empty() => {
            let mut seen = BTreeSet::new();
            let mut fields = String::new();
            for field in &obj.fields {
                let field = &field.node;
                let name = &field.name.node;
                if !seen.insert(name) {
                    return Err(format!("campo duplicado: {name}").into());
                }
                write!(
                    fields,
                    " {}: {};",
                    quote(name),
                    ts_type(&field.ty.node, types, false)?
                )?;
            }
            Ok(format!("{{{fields} }}"))
        }
        _ => Err("use somente objetos não vazios, tipos de entrada, enums e escalares".into()),
    }
}

// A assinatura prometida ao TypeScript deve descrever exatamente a seleção
// enviada. Não remover campos silenciosamente para quebrar um ciclo.
fn selection(ty: &Type, types: &Types, depth: usize, budget: &mut usize) -> Result<String> {
    let mut base = &ty.base;
    while let BaseType::List(inner) = base {
        base = &inner.base;
    }
    if depth > 8 || *budget == 0 {
        return Err("seleção cíclica ou acima de 8 níveis ou 64 campos".into());
    }
    *budget -= 1;
    let mut result = String::new();
    if let BaseType::Named(name) = base
        && let Some(TypeKind::Object(obj)) = types.get(name)
    {
        result.push_str(" {");
        for field in &obj.fields {
            let f = &field.node;
            if f.arguments
                .iter()
                .any(|a| !a.node.ty.node.nullable && a.node.default_value.is_none())
            {
                return Err(format!(
                    "argumento obrigatório em campo aninhado: {name}.{}",
                    f.name.node
                )
                .into());
            }
            write!(
                result,
                " {}{}",
                f.name.node,
                selection(&f.ty.node, types, depth + 1, budget)?
            )?;
        }
        result.push_str(" }");
    }
    Ok(result)
}

fn method(action: &str, field: &FieldDefinition, types: &Types) -> Result<String> {
    let name = &field.name.node;
    check_method(name)?;
    let (inputs, optional) = input_type(&field.arguments, types)?;
    let default = if optional { " = {}" } else { "" };
    let output = ts_type(&field.ty.node, types, false)?;
    let mut variables = Vec::new();
    let mut bindings = Vec::new();
    for arg in &field.arguments {
        let arg = &arg.node;
        let key = &arg.name.node;
        let mut variable = format!("${key}: {}", arg.ty.node);
        if let Some(value) = &arg.default_value {
            write!(variable, " = {}", value.node)?;
        }
        variables.push(variable);
        bindings.push(format!("{key}: ${key}"));
    }
    let parens = |items: Vec<String>| {
        if items.is_empty() {
            String::new()
        } else {
            format!("({})", items.join(", "))
        }
    };
    let mut budget = 64;
    let fields = selection(&field.ty.node, types, 1, &mut budget)?;
    let query = format!(
        "{action} Arara_{}{} {{ {name}{}{fields} }}",
        name,
        parens(variables),
        parens(bindings)
    );
    if query.len() > 60 * 1024 {
        return Err(format!("operação grande demais: {name}").into());
    }
    let key = quote(name);
    Ok(format!(
        "      [{key}](args: {inputs}{default}, signal?: AbortSignal): Promise<{output}> {{\n        return execute({key}, {}, args, signal);\n      }},\n",
        quote(&query)
    ))
}

// O parser de SDL usa recursão também em tipos e valores padrão. Limite
// a profundidade antes de construir a árvore, ignorando descrições e comentários.
fn check_depth(source: &str) -> Result<()> {
    let mut bytes = source.as_bytes();
    let mut depth = 0usize;
    while let Some((&first, rest)) = bytes.split_first() {
        if first == b'#' {
            bytes = rest
                .splitn(2, |b| matches!(b, b'\n' | b'\r'))
                .nth(1)
                .unwrap_or_default();
            continue;
        }
        if first == b'"' {
            let delimiter = if bytes.starts_with(b"\"\"\"") { 3 } else { 1 };
            let end = &bytes[..delimiter];
            bytes = &bytes[delimiter..];
            while !bytes.is_empty() && !bytes.starts_with(end) {
                let take = if bytes[0] == b'\\' && bytes.len() > 1 {
                    2
                } else {
                    1
                };
                bytes = &bytes[take..];
            }
            bytes = bytes.strip_prefix(end).ok_or("texto SDL não terminado")?;
            continue;
        }
        match first {
            b'[' | b'{' | b'(' => depth += 1,
            b']' | b'}' | b')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth > 32 {
            return Err("SDL com mais de 32 níveis sintáticos".into());
        }
        bytes = rest;
    }
    Ok(())
}

pub(super) fn generate(source: &str) -> Result<String> {
    check_depth(source)?;
    let mut types = Types::new();
    let mut roots = None;
    for def in parse_schema(source)?.definitions {
        match def {
            TypeSystemDefinition::Type(def) => {
                if def.node.extend || types.insert(def.node.name.node, def.node.kind).is_some() {
                    return Err("extensão ou tipo GraphQL duplicado".into());
                }
            }
            TypeSystemDefinition::Schema(def) => {
                if roots.is_some() || def.node.extend || def.node.subscription.is_some() {
                    return Err("declare um único schema com query e mutation opcional".into());
                }
                roots = Some((
                    def.node.query.ok_or("query ausente")?.node,
                    def.node.mutation.map(|m| m.node),
                ));
            }
            TypeSystemDefinition::Directive(_) => {}
        }
    }
    let (query, mutation) = if let Some(pair) = roots {
        pair
    } else {
        if types.contains_key("Subscription") {
            return Err("subscriptions não suportadas".into());
        }
        (
            Name::new("Query"),
            types
                .contains_key("Mutation")
                .then(|| Name::new("Mutation")),
        )
    };

    let mut code = String::from(TRANSPORT);
    code.push_str("export type Types = {\n");
    for (name, kind) in &types {
        writeln!(code, "  {}: {};", quote(name), model(name, kind, &types)?)?;
    }
    code.push_str("};\n\n");
    code.push_str(include_str!("graph.ts.in"));
    for (action, root) in [("query", Some(query)), ("mutation", mutation)] {
        let Some(root) = root else { continue };
        let Some(TypeKind::Object(obj)) = types.get(&root) else {
            return Err(format!("raiz GraphQL inválida ou ausente: {root}").into());
        };
        writeln!(code, "    {action}: {{")?;
        for field in &obj.fields {
            code.push_str(&method(action, &field.node, &types)?);
            check_size(&code)?;
        }
        code.push_str("    },\n");
    }
    code.push_str("  };\n}\n");
    Ok(code)
}
