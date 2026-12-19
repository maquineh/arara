use super::{TRANSPORT, check_method, check_size, quote};
use crate::Result;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

type Object = Map<String, Value>;

fn object(value: &Value) -> Result<&Object> {
    value
        .as_object()
        .ok_or_else(|| "objeto OpenAPI inválido".into())
}

fn text(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "texto OpenAPI ausente ou vazio".into())
}

fn schema_type(schema: &Value, schemas: &Object) -> Result<String> {
    if ["allOf", "oneOf", "anyOf", "not"]
        .iter()
        .any(|key| schema.get(key).is_some())
    {
        return Err("composição de esquemas OpenAPI não suportada".into());
    }
    let ty = if let Some(reference) = schema.get("$ref") {
        let name = text(reference)?
            .strip_prefix("#/components/schemas/")
            .ok_or("somente referências locais a components/schemas são aceitas")?;
        if !schemas.contains_key(name) {
            return Err(format!("esquema inexistente: {name}").into());
        }
        format!("Schemas[{}]", quote(name))
    } else if let Some(values) = schema.get("enum") {
        let items = values
            .as_array()
            .filter(|v| !v.is_empty())
            .ok_or("enum inválido")?;
        if items.iter().any(|v| v.is_array() || v.is_object()) {
            return Err("use valores escalares no enum".into());
        }
        items
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" | ")
    } else {
        match schema["type"].as_str() {
            Some("string") => "string".into(),
            Some("integer" | "number") => "number".into(),
            Some("boolean") => "boolean".into(),
            Some("array") => format!("Array<{}>", schema_type(&schema["items"], schemas)?),
            Some("object") => {
                let mut required = BTreeSet::new();
                if let Some(fields) = schema.get("required") {
                    for field in fields.as_array().ok_or("required deve ser uma lista")? {
                        required.insert(text(field)?);
                    }
                }
                let mut fields = String::new();
                if let Some(props) = schema.get("properties") {
                    for (name, field) in object(props)? {
                        let marker = if required.remove(name.as_str()) {
                            ""
                        } else {
                            "?"
                        };
                        write!(
                            fields,
                            " {}{marker}: {};",
                            quote(name),
                            schema_type(field, schemas)?
                        )?;
                    }
                }
                if !required.is_empty() {
                    return Err("campo obrigatório ausente em properties".into());
                }
                if fields.is_empty() {
                    let extra = match schema.get("additionalProperties") {
                        Some(Value::Bool(false)) => "never".into(),
                        None | Some(Value::Bool(true)) => "unknown".into(),
                        Some(other) => schema_type(other, schemas)?,
                    };
                    format!("Record<string, {extra}>")
                } else {
                    if schema["additionalProperties"].is_object() {
                        return Err("mapa com propriedades fixas não suportado".into());
                    }
                    format!("{{{fields} }}")
                }
            }
            _ => return Err("esquema OpenAPI sem tipo ou não suportado".into()),
        }
    };
    Ok(if schema["nullable"] == true {
        format!("{ty} | null")
    } else {
        ty
    })
}

fn placeholders(path: &str) -> Result<BTreeSet<&str>> {
    let mut keys = BTreeSet::new();
    if path == "/" {
        return Ok(keys);
    }
    for part in path
        .strip_prefix('/')
        .ok_or("a rota deve começar com /")?
        .split('/')
    {
        let param = part.strip_prefix('{').and_then(|s| s.strip_suffix('}'));
        let name = param.unwrap_or(part);
        if matches!(name, "" | "." | "..")
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-~".contains(&c))
        {
            return Err(format!("segmento de rota inválido: {part}").into());
        }
        if param.is_some() {
            keys.insert(name);
        }
    }
    Ok(keys)
}

fn result_type(op: &Value, schemas: &Object) -> Result<(String, bool)> {
    let mut results = BTreeSet::new();
    let mut stream = false;
    for (code, response) in object(&op["responses"])? {
        if !code.starts_with('2') {
            continue;
        }
        if response.get("$ref").is_some() {
            return Err("declare responses diretamente na operação".into());
        }
        let ty = match response.get("content") {
            None => "void".into(),
            Some(content) if content.get("application/json").is_some() => {
                schema_type(&content["application/json"]["schema"], schemas)?
            }
            Some(content) if content.get("text/event-stream").is_some() => {
                stream = true;
                "Response".into()
            }
            _ => return Err("resposta deve ser JSON, SSE ou vazia".into()),
        };
        results.insert(ty);
    }
    if results.is_empty() || (stream && results.len() > 1) {
        return Err("declare respostas 2xx compatíveis".into());
    }
    Ok((results.into_iter().collect::<Vec<_>>().join(" | "), stream))
}

fn operation(
    path: &str,
    method: &str,
    item: &Value,
    op: &Value,
    schemas: &Object,
) -> Result<String> {
    let name = text(&op["operationId"])?;
    check_method(name)?;
    let mut parameters = BTreeMap::new();
    for level in [item, op] {
        let mut seen = BTreeSet::new();
        if let Some(params) = level.get("parameters") {
            for p in params.as_array().ok_or("parameters deve ser uma lista")? {
                let key = (text(&p["in"])?, text(&p["name"])?);
                if !seen.insert(key) {
                    return Err(format!("parâmetro duplicado: {}", key.1).into());
                }
                parameters.insert(key, p);
            }
        }
    }
    let mut keys = placeholders(path)?;
    let mut query = BTreeMap::new();
    let mut tenant = false;
    let mut args = BTreeMap::new();
    for ((location, key), p) in parameters {
        let required = p["required"] == true;
        match location {
            "header" if key.eq_ignore_ascii_case("X-Tenant-ID") => {
                tenant = required;
                continue;
            }
            "query" => {
                query.insert(key, required);
            }
            "path" if required && keys.remove(key) => {}
            _ => {
                return Err(
                    format!("parâmetro não suportado ou inválido: {location} {key}").into(),
                );
            }
        }
        let schema = &p["schema"];
        if schema["nullable"] == true
            || !matches!(
                schema["type"].as_str(),
                Some("string" | "integer" | "number" | "boolean")
            )
        {
            return Err("parâmetros de rota e consulta devem ser escalares não nulos".into());
        }
        if matches!(key, "body" | "__proto__" | "constructor" | "toString")
            || args
                .insert(key, (required, schema_type(schema, schemas)?))
                .is_some()
        {
            return Err(format!("parâmetro reservado ou duplicado: {key}").into());
        }
    }
    if !keys.is_empty() {
        return Err(format!("rota sem parâmetro correspondente: {path}").into());
    }
    let body = op.get("requestBody");
    if let Some(b) = body {
        if method == "get" {
            return Err("GET com corpo não suportado".into());
        }
        let ty = schema_type(&b["content"]["application/json"]["schema"], schemas)?;
        args.insert("body", (b["required"] == true, ty));
    }
    let default = if args.values().any(|(required, _)| *required) {
        ""
    } else {
        " = {}"
    };
    let mut fields = String::new();
    for (key, (required, ty)) in args {
        let marker = if required { "" } else { "?" };
        write!(fields, " {}{marker}: {ty};", quote(key))?;
    }
    let args_type = if fields.is_empty() {
        "Record<string, never>".into()
    } else {
        format!("{{{fields} }}")
    };
    let (result, stream) = result_type(op, schemas)?;
    let route = json!({
        "method":method.to_ascii_uppercase(), "path":path, "query":query,
        "stream":stream, "tenant":tenant, "body":body.map(|b| b["required"] == true),
    });
    Ok(format!(
        "    [{}](args: {args_type}{default}, signal?: AbortSignal): Promise<{result}> {{\n      return call({route}, args, signal);\n    }},\n",
        quote(name)
    ))
}

pub(super) fn generate(source: &str) -> Result<String> {
    let spec: Value = serde_json::from_str(source)?;
    if !text(&spec["openapi"])?.starts_with("3.0.") {
        return Err("esperado OpenAPI 3.0 em JSON".into());
    }
    let empty = Object::new();
    let schemas = spec["components"]
        .get("schemas")
        .map(object)
        .transpose()?
        .unwrap_or(&empty);
    let mut code = String::from(TRANSPORT);
    code.push_str("export type Schemas = {\n");
    for (name, schema) in schemas {
        if schema.get("$ref").is_some() {
            return Err("aliases diretos em components/schemas não suportados".into());
        }
        writeln!(
            code,
            "  {}: {};",
            quote(name),
            schema_type(schema, schemas)?
        )?;
    }
    code.push_str("};\n\n");
    code.push_str(include_str!("rest.ts.in"));
    let mut methods = BTreeSet::new();
    for (path, item) in object(&spec["paths"])? {
        for (verb, op) in object(item)? {
            match verb.as_str() {
                "parameters" | "summary" | "description" | "servers" => continue,
                "get" | "post" | "put" | "patch" | "delete" => {}
                key if key.starts_with("x-") => continue,
                _ => return Err(format!("operação não suportada: {verb}").into()),
            }
            let id = text(&op["operationId"])?;
            if !methods.insert(id) {
                return Err(format!("operationId duplicado: {id}").into());
            }
            code.push_str(&operation(path, verb, item, op, schemas)?);
            check_size(&code)?;
        }
    }
    if methods.is_empty() {
        return Err("nenhuma operação OpenAPI".into());
    }
    code.push_str("  };\n}\n");
    Ok(code)
}
