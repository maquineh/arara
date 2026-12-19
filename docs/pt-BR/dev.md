# Arara dev

[English](../dev.md) · **Português (Brasil)** · [Todos os guias](README.md)

Use `arara dev` para recompilar e reiniciar a aplicação automaticamente ao salvar uma mudança. A cada compilação bem-sucedida, o supervisor encerra a instância anterior e executa o novo binário com o argumento `serve`. Se houver erro de compilação, a versão anterior continua atendendo. Corrija o código e salve para tentar de novo.

## Iniciar

Instale a [CLI](cli.md) e entre na pasta do projeto que contém `Cargo.toml`. Exporte as variáveis do banco e da autenticação. Revise as mudanças de esquema com `cargo run -- plan` e aplique as necessárias com `cargo run -- migrate`. O supervisor nunca aplica migrations.

```sh
cd loja
arara dev
```

Abra [Swagger UI](http://127.0.0.1:3000/docs) com o endereço padrão. Para testar em uma máquina isolada, sem proxy e com o servidor em loopback, use `ARARA_DEV_NO_AUTH=1 arara dev`. Para parar o supervisor e a aplicação, pressione Ctrl+C. As variáveis são herdadas do processo da CLI. Reinicie a CLI para mudar o ambiente.

## Opções

| Opção | Efeito |
| --- | --- |
| `--bin loja` | Escolhe o executável quando o projeto tem mais de um binário |
| `--watch templates` | Acrescenta um arquivo ou diretório existente. Pode ser repetida |
| `--debounce-ms 500` | Aguarda o tempo indicado sem alterações antes de compilar. Aceita de 100 a 10000 ms. Padrão de 350 ms |

```sh
arara dev --bin loja --watch templates --watch ../arara/src --debounce-ms 500
```

O supervisor monitora `src/` e seus subdiretórios, `Cargo.toml`, `build.rs` e `.cargo/config.toml`. O exemplo também observa os templates da aplicação e uma cópia local do Arara. Ao editar o framework, confirme que o projeto depende desse caminho. A opção `--watch` solicita um novo build e reinicia o processo. O Cargo continua decidindo quais arquivos recompilar.

A cada 100 ms, a CLI compara nomes, tamanhos e horários de modificação. Ela ignora diretórios `target`, `.git` e `node_modules`, o arquivo temporário de geração da CLI e links simbólicos encontrados na travessia. Prefira diretórios pequenos e evite incluir arquivos que a aplicação grava durante a execução, como logs. O caminho do executável vem da saída JSON do Cargo, inclusive com `CARGO_TARGET_DIR` personalizado.

## Efeitos da reinicialização

Altere, por exemplo, um limite em `src/api/produto.rs` e mantenha a descrição do campo no OpenAPI sincronizada com a regra de validação. Salve o arquivo e aguarde o novo PID no terminal. Recarregue a página do Swagger para ver a mudança.

A troca do processo interrompe conexões abertas, inclusive WebSockets e SSE, e descarta estado em memória. Há um breve intervalo até o novo processo abrir a porta. Uma falha durante a inicialização do novo binário, como uma migration pendente, deixa a API parada até a próxima alteração ou reinicialização manual. Use o comando em desenvolvimento.

## Teste automatizado

Na raiz do Arara, execute `cargo test --locked -p arara-cli --test dev`. Em Unix o teste inicia um servidor TCP temporário, induz um erro de compilação, confirma a disponibilidade da versão anterior, testa a recuperação e a observação de uma pasta adicional e verifica a liberação da porta após SIGINT.
