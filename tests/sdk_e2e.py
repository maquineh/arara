"""Gera os SDKs de uma loja real, compila em TS strict e exercita o JS com Node.
Opcionalmente cria PostgreSQL isolado em loopback para validar o HTTP ponta a ponta.
"""
from argparse import ArgumentParser
import os
import secrets
import socket
from pathlib import Path
from select import select
from subprocess import PIPE, Popen, run
from tempfile import TemporaryDirectory

parser = ArgumentParser(description=__doc__)
parser.add_argument("cli", type=Path)
parser.add_argument("loja", type=Path)
parser.add_argument("--postgres", action="store_true")
args = parser.parse_args()
cli, app = [str(p.resolve(strict=True)) for p in (args.cli, args.loja)]
env = {k: v for k, v in os.environ.items() if not k.startswith(("ARARA_", "PG"))}

TYPES = """
import {createClient, Schemas} from './sdk';
import {createClient as gql, Types} from './graph';
import {createClient as custom} from './custom';

export async function example(baseUrl: string) {
  const api = createClient({ baseUrl, tenant: 'acme' });
  const page: Schemas['Produto.Page'] = await api.listProduto({ per_page: 10 });
  const item: Schemas['Produto'] = await api.createProduto({ body: { nome: 'Açaí', preco: 900, ativo: true } });
  await api.updateProduto({ id: item.id, body: { nome: 'Açaí', preco: 1000, ativo: true } });
  const stream: Response = await api.eventsProduto();
  const graph = gql({ baseUrl });
  const product: Types['ModelProduto'] | null = await graph.query.produtosById({ id: String(item.id) });
  const total: string | undefined = (await graph.query.produtos())?.total;
  // @ts-expect-error O preço em REST é um número
  await api.createProduto({ body: { nome: 'Café', preco: '100', ativo: true } });
  // @ts-expect-error O argumento id é obrigatório
  await graph.query.produtosById();
  // @ts-expect-error O enum aceita apenas ACTIVE ou INACTIVE
  await custom({baseUrl}).mutation.save({ input: { status: 'REMOVED' } });
  return { stream, page, product, total };
}
"""

CHECK = r"""
const assert = require('node:assert/strict');
const rest = require('./sdk');
const gql = require('./graph');
const custom = require('./custom');
const body = { nome: 'Açaí', preco: 990, ativo: true };

async function check() {
  const baseUrl = 'https://api.example.test/v1/';
  let counter = 0, req;
  let response = () => Response.json({ id: 2, ...body });
  const options = { baseUrl, tenant: 'acme', token: async () => 't' + ++counter,
    fetch: async (url, init) => { req = { url, ...init }; return response(); } };
  const api = rest.createClient(options);
  await api.listProduto({ page: 3, per_page: 5 });
  assert.equal(req.url, baseUrl + 'produtos?page=3&per_page=5');
  assert.equal(req.headers.get('Authorization'), 'Bearer t1');
  assert.equal(req.headers.get('X-Tenant-ID'), 'acme');
  assert.equal(req.redirect, 'error');
  assert.equal(req.credentials, 'omit');
  const { signal } = new AbortController();
  await api.updateProduto({id: 2, body}, signal);
  assert.equal(req.method, 'PUT');
  assert.equal(req.url, baseUrl + 'produtos/2');
  assert.equal(req.signal, signal);
  assert.equal(req.headers.get('Authorization'), 'Bearer t2');
  assert.deepEqual(JSON.parse(req.body), body);
  response = () => new Response(null, { status: 204 });
  assert.equal(await api.deleteProduto({id: 2}), undefined);
  response = () => new Response('data: ok\n\n');
  assert.equal(await (await api.eventsProduto()).text(), 'data: ok\n\n');
  assert.equal(req.headers.get('Accept'), 'text/event-stream');
  response = () => Response.json({ erro: 'negado' }, { status: 403 });
  await assert.rejects(api.getProduto({id: 2}), e =>
    e instanceof rest.ApiError && e.status === 403 && e.details.erro === 'negado');
  response = () => new Response('{"id":9007199254740993}');
  await assert.rejects(api.getProduto({id: 2}), RangeError);
  await assert.rejects(api.getProduto({id: 2 ** 53}), RangeError);
  await assert.rejects(api.getProduto({id: '..'}), TypeError);
  await assert.rejects(rest.createClient({baseUrl}).listProduto(), TypeError);
  assert.throws(() => rest.createClient({baseUrl: 'http://api.example.test'}), TypeError);
  assert.throws(() => rest.createClient({baseUrl: 'https://u:p@api.example.test'}), TypeError);

  const graph = gql.createClient(options);
  response = () => Response.json({ data: { produtosById: { id: '2', preco: '990' } } });
  assert.equal((await graph.query.produtosById({id: '2'})).preco, '990');
  assert.equal(req.url, baseUrl + 'graphql');
  assert.equal(req.method, 'POST');
  assert.deepEqual(JSON.parse(req.body).variables, {id: '2'});
  response = () => Response.json({ data: {produtosById: null}, errors: [{message:'negado'}] });
  await assert.rejects(graph.query.produtosById({id:'2'}), e =>
    e instanceof gql.ApiError && e.status === 200 && e.details[0].message === 'negado');
  response = () => Response.json({data: {save: true}});
  const input = { status: 'ACTIVE', name: '" } mutation { unsafe } #' };
  assert.equal(await custom.createClient(options).mutation.save({input}), true);
  const {query, variables} = JSON.parse(req.body);
  assert.match(query, /^mutation Arara_save/);
  assert(!query.includes('unsafe'));
  assert.deepEqual(variables, {input});
  console.log('TS strict e JS com Fetch simulado passaram.');
}

async function live(baseUrl) {
  const client = require('./live').createClient({baseUrl});
  const graph = gql.createClient({baseUrl});
  const {id} = await client.createProduto({body});
  assert.deepEqual(await client.getProduto({id}), {id, ...body});
  assert.equal((await client.listProduto()).total, 1);
  const page = await graph.query.produtos();
  assert.equal(page.total, '1');
  assert.equal(page.items[0].preco, '990');
  assert.equal(page.items[0].id, String(id));
  await client.updateProduto({id, body: {...body, preco: 1000}});
  assert.equal((await graph.query.produtosById({id: String(id)})).preco, '1000');
  await client.deleteProduto({id});
  await assert.rejects(client.getProduto({id}), {status: 404});
  await assert.rejects(graph.query.produtosById({id: String(id)}), gql.ApiError);
  assert.equal((await graph.query.produtos({perPage: 1})).total, '0');
  console.log('CRUD e GraphQL com PostgreSQL passaram.');
}

(process.argv[2] ? live(process.argv[2]) : check()).catch(e => { console.error(e); process.exitCode = 1; });
"""


def postgres():
    """A instância descartável usa senha aleatória e escuta apenas em loopback."""
    with TemporaryDirectory(prefix="arara-sdk-pg-") as db:
        data = str(Path(db) / "data")
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        password = secrets.token_urlsafe(24)
        secret = Path(db) / "pw"
        secret.write_text(password + "\n", encoding="utf-8")
        command("initdb", "-D", data, "--no-locale", "-E", "UTF8", "-U", "sdk",
                "--auth-local=reject", "--auth-host=scram-sha-256", f"--pwfile={secret}")
        secret.unlink()
        command("pg_ctl", "-D", data,
                "-o", f"-h 127.0.0.1 -p {port} -k ''", "-w", "start")
        try:
            config = dict(env, ARARA_DEV_NO_AUTH="1", ARARA_BIND="127.0.0.1:0", ARARA_GRAPHQL="1",
                          ARARA_POSTGRES_URL=f"postgresql://sdk:{password}@127.0.0.1:{port}/postgres?sslmode=disable")
            command(app, "migrate", config=config)
            with Popen([app, "serve"], stdout=PIPE, text=True, env=config, cwd=root) as service:
                try:
                    if not select([service.stdout], [], [], 30)[0]:
                        raise TimeoutError("Inicialização da loja")
                    line = service.stdout.readline().strip()
                    if not line.startswith("Swagger UI em http://127.0.0.1:"):
                        raise RuntimeError(line)
                    command("node", "check.cjs", line.split()[3].removesuffix("/docs"))
                finally:
                    service.terminate()
                    service.wait(10)
        finally:
            command("pg_ctl", "-D", data, "-m", "fast", "-w", "stop")


def command(*args, config=env, stdout=None):
    run(args, check=True, env=config, stdout=stdout, cwd=root, timeout=60)


with TemporaryDirectory(prefix="arara-sdk-") as temp:
    root = Path(temp)
    for kind, name, config in [
        ("openapi", "sdk", dict(env, ARARA_TENANTS="acme:loja_a")),
        ("openapi", "live", dict(env, ARARA_DEV_NO_AUTH="1")),
        ("graphql", "graph", env),
    ]:
        with (root / f"{name}.contract").open("wb") as contract:
            command(app, "export", kind, config=config, stdout=contract)
        command(cli, "sdk", kind, "--input", f"{name}.contract", "--out", f"{name}.ts")
    (root / "custom.graphql").write_text("""
        enum Status { ACTIVE INACTIVE }
        input SaveInput { name: String status: Status! }
        type Query { ready: Boolean! }
        type Mutation { save(input: SaveInput!): Boolean! }
    """, encoding="utf-8")
    command(cli, "sdk", "graphql", "--input", "custom.graphql", "--out", "custom.ts")
    (root / "types.ts").write_text(TYPES, encoding="utf-8")
    (root / "check.cjs").write_text(CHECK, encoding="utf-8")
    command("tsc", "--strict", "--noEmitOnError", "--noUncheckedIndexedAccess",
            "--exactOptionalPropertyTypes", "--noUnusedLocals", "--noUnusedParameters",
            "--target", "ES2022", "--module", "commonjs", "types.ts", "live.ts")
    command("node", "check.cjs")
    if args.postgres:
        postgres()
