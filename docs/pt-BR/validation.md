# Validação de DTOs

[English](../validation.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `Validated<T>` como último argumento do handler para receber um objeto JSON já validado. O extrator está disponível mesmo com `default-features = false` e funciona em rotas escritas à mão e em APIs geradas pela CLI.

## Criar uma rota

Neste exemplo, o cliente fornece nome e idade. O DTO omite o ID criado pelo banco. Com `deny_unknown_fields`, tentativas de enviar `id` ou outros atributos fora do contrato recebem HTTP 422.

```rust
use arara::{App, validation::{Validate, Validated, ValidationErrors}};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cadastro {
    nome: String,
    idade: i64,
}

impl Validate for Cadastro {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::default();
        errors.text("nome", &self.nome, 1, 120);
        errors.integer("idade", self.idade, 0, 120);
        errors.finish()
    }
}

async fn cadastrar(Validated(dados): Validated<Cadastro>) -> String {
    dados.nome
}

fn app() -> App {
    App::new().post("/cadastros", cadastrar)
}
```

## Entender as rejeições

Uma requisição com `Content-Type: application/json` e corpo `{"nome":"  ","idade":121}` retorna HTTP 422 com os dois erros.

```json
{
  "erro": "dados inválidos",
  "campos": {
    "nome": ["obrigatório"],
    "idade": ["valor permitido de 0 a 120"]
  }
}
```

| HTTP | Situação | Resposta do extrator |
| --- | --- | --- |
| 400 | Sintaxe JSON inválida ou corpo vazio | Mensagem em `erro` |
| 413 | Corpo acima do limite configurado | Mensagem em `erro` se a rejeição vier do extrator. Um middleware pode interceptar a requisição antes dele |
| 415 | Tipo de conteúdo ausente ou incompatível | Mensagem em `erro` |
| 422 | Estrutura incompatível com o DTO, por exemplo um array ou campo obrigatório ausente | Mensagem em `erro` e lista geral em `campos["$"]` |
| 422 | Regras de `Validate` violadas | Mensagem em `erro` e listas por atributo em `campos` |

O extrator aceita `application/json` e variantes `application/*+json`. A desserialização ocorre antes das regras de negócio. Campos repetidos em structs com `Deserialize` derivado falham nessa etapa. Erros de estrutura usam uma mensagem fixa para evitar refletir fragmentos do corpo recebido.

## Escolher as regras

- `text` rejeita strings vazias, compostas só de espaços em branco ou que contenham o caractere NUL. Mede o texto original em valores escalares Unicode, com limites inclusivos. A validação preserva o conteúdo recebido.
- `integer` verifica os limites inclusivos de um `i64`.
- `email` verifica a sintaxe de endereços ASCII comuns com domínio contendo ponto. Aceita endereços como `ana+loja@exemplo.com.br`. A verificação de posse do endereço exige uma etapa separada.
- `add` permite acrescentar regras de negócio, como `errors.add("fim", "deve ocorrer depois do início")`. Use mensagens públicas sem valores sensíveis.
- `finish` reúne todas as violações. Fora de uma rota, chame `dto.validate()` e consulte `errors.fields()` no resultado de erro.
