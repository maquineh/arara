use crate::{
    Result,
    schema::{Field, Kind, Resource},
};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};

const INDEX: &str = "src/api/mod.rs";
const NEXT: &str = "src/api/.arara-next";
const MARKER: &str = "// arara: ";

pub fn registry(entries: &[Resource]) -> String {
    let mut code = String::from("// Gerado pela CLI. Edite os recursos nos módulos individuais.\n");
    for r in entries {
        code.push_str(&format!(
            "{MARKER}{} {}\nmod {};\n",
            r.module, r.table, r.module
        ));
    }
    let qualifier = if entries.is_empty() { "" } else { "mut " };
    code.push_str(&format!(
        "\npub fn register({qualifier}app: arara::crud::Application) -> arara::crud::Application {{\n"
    ));
    for r in entries {
        code.push_str(&format!(
            "    app = app.resource::<{}::{}>();\n",
            r.module, r.model
        ));
    }
    code.push_str("    app\n}\n");
    code
}

fn read_registry(raw: &str) -> Result<Vec<Resource>> {
    let entries: Vec<_> = raw
        .lines()
        .filter_map(|line| line.strip_prefix(MARKER))
        .map(|line| {
            let (module, table) = line.split_once(' ').ok_or("registro inválido")?;
            Resource::new(module, table)
        })
        .collect::<Result<_>>()?;
    if raw.replace("\r\n", "\n") != registry(&entries) {
        return Err(
            "src/api/mod.rs foi alterado. Restaure o registro antes de gerar outro recurso".into(),
        );
    }
    Ok(entries)
}

fn limit(n: i64) -> String {
    match n {
        i64::MIN => "i64::MIN".into(),
        i64::MAX => "i64::MAX".into(),
        _ => n.to_string(),
    }
}

// Use as larguras padrão de chamadas e literais do rustfmt também quando o
// componente não estiver instalado no ambiente de geração.
fn validation_call(method: &str, args: &[String]) -> String {
    let line = args.join(", ");
    let contents = if line.len() <= 60 {
        line
    } else {
        format!("\n            {},\n        ", args.join(",\n            "))
    };
    format!("        errors.{method}({contents});\n")
}

fn render(resource: &Resource, fields: &[Field]) -> String {
    let mut declarations = String::new();
    let mut construct = vec![String::from("id")];
    let mut validation = String::new();
    let mut schema = String::new();
    for Field { name, kind } in fields {
        let (ty, descriptor) = match kind {
            Kind::Text { min, max, email } => {
                let mut args = vec![format!("\"{name}\""), format!("&self.{name}")];
                args.extend([min.to_string(), max.to_string()]);
                validation.push_str(&validation_call("text", &args));
                if *email {
                    validation.push_str(&validation_call("email", &args[..2]));
                }
                (
                    "String",
                    format!(
                        "Kind::Text {{\n                    min: {min},\n                    max: {max},\n                    email: {email},\n                }}"
                    ),
                )
            }
            Kind::Integer { min, max } => {
                let (min, max) = (limit(*min), limit(*max));
                validation.push_str(&validation_call(
                    "integer",
                    &[
                        format!("\"{name}\""),
                        format!("self.{name}"),
                        min.clone(),
                        max.clone(),
                    ],
                ));
                (
                    "i64",
                    format!(
                        "Kind::Integer {{\n                    min: {min},\n                    max: {max},\n                }}"
                    ),
                )
            }
            Kind::Boolean => ("bool", "Kind::Boolean".into()),
        };
        declarations.push_str(&format!("    {name}: {ty},\n"));
        construct.push(format!("{name}: input.{name}"));
        schema.push_str(&format!(
            "            Field {{\n                name: \"{name}\",\n                kind: {descriptor},\n            }},\n"
        ));
    }
    let inline = construct.join(", ");
    let construct = if inline.len() <= 18 {
        format!(" {inline} ")
    } else {
        format!(
            "\n            {},\n        ",
            construct.join(",\n            ")
        )
    };
    let schema = if fields.len() == 1 {
        schema.trim().trim_end_matches(',').replace("\n    ", "\n")
    } else {
        format!("\n{schema}        ")
    };
    let validation = if validation.is_empty() {
        "        Ok(())\n".to_owned()
    } else {
        format!(
            "        let mut errors = ValidationErrors::default();\n{validation}        errors.finish()\n"
        )
    };
    include_str!("../templates/resource.rs.in")
        .replace("@MODEL@", &resource.model)
        .replace("@TABLE@", &resource.table)
        .replace("@FIELDS@", &declarations)
        .replace("@SCHEMA@", &schema)
        .replace("@CONSTRUCT@", &construct)
        .replace("@VALIDATION@", &validation)
}

// O arquivo temporário exclusivo serializa duas execuções da CLI. A troca por
// rename só publica o novo registro quando o módulo já foi gravado por inteiro.
fn install(mut next: File, resource: Resource, fields: &[Field]) -> Result<()> {
    let raw = fs::read_to_string(INDEX)?;
    let mut entries = read_registry(&raw)?;
    if entries.iter().any(|r| {
        r.module == resource.module || r.table == resource.table || r.model == resource.model
    }) {
        return Err("recurso, modelo ou tabela já registrado".into());
    }
    let file = format!("src/api/{}.rs", resource.module);
    let code = render(&resource, fields);
    entries.push(resource);
    entries.sort_by(|a, b| a.module.cmp(&b.module));
    next.write_all(registry(&entries).as_bytes())?;
    drop(next);
    let mut output = File::create_new(&file)?;
    let write = output.write_all(code.as_bytes());
    drop(output);
    let publish = write.and_then(|_| {
        if fs::read_to_string(INDEX)? != raw {
            return Err(std::io::Error::other(
                "o registro foi alterado durante a geração",
            ));
        }
        fs::rename(NEXT, INDEX)
    });
    if let Err(e) = publish {
        let _ = fs::remove_file(file);
        return Err(e.into());
    }
    Ok(())
}

pub fn add(module: &str, args: &[String]) -> Result<()> {
    let (resource, fields) = Resource::parse(module, args)?;
    let table = resource.table.clone();
    if !Path::new("Cargo.toml").is_file()
        || !Path::new(INDEX).is_file()
        || ["src", "src/api", INDEX]
            .iter()
            .any(|s| Path::new(s).is_symlink())
    {
        return Err(
            "execute na raiz de um projeto criado com arara new, sem links em src/api".into(),
        );
    }
    let next = File::create_new(NEXT)?;
    let result = install(next, resource, &fields);
    if result.is_err() {
        let _ = fs::remove_file(NEXT);
    }
    result?;
    println!("Criado src/api/{module}.rs para /{table}. Confira cargo run -- plan.");
    Ok(())
}
