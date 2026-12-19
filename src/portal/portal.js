'use strict';

const $ = selector => document.querySelector(selector);
const main = $('main');
const dialog = $('dialog');
const search = $('#query');
const resources = new Map();
const pages = new Map();
const mobile = matchMedia('(max-width: 850px)');
let meta, spec, schemas, operations;

// Dados de contrato e busca entram na árvore somente como texto.
function el(tag, cls = '', ...content) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  node.append(...content);
  return node;
}
function icon(name) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  const use = document.createElementNS(ns, 'use');
  use.setAttribute('href', '#' + name);
  svg.append(use);
  svg.setAttribute('aria-hidden', 'true');
  return svg;
}
function link(href, cls, ...children) {
  const item = el('a', cls, ...children);
  item.href = href;
  return item;
}
function download(file) {
  const item = link('/portal/' + file, 'download', icon('download'), file);
  item.download = file;
  return item;
}
const code = text => el('code', '', text);
const p = (...items) => el('p', '', ...items);
const h2 = text => el('h2', '', text);
const method = op => el('b', 'method ' + op.method, op.method.toUpperCase());
const modelHash = name => '#modelo/' + encodeURIComponent(name);
const opLink = op => link(op.hash, 'route', method(op), code(op.path));
const text = value => JSON.stringify(value, null, 2);
const normalize = s => s.toLowerCase().normalize('NFD').replace(/\p{M}/gu, '');

function highlight(block, source) {
  const token = /('[^'\n]*'|"(?:[^"\\]|\\.)*"|\b(?:const|await|import|from|curl|arara|cargo|true|false)\b|--?[a-zA-Z-]+|\b\d+\b)/g;
  block.replaceChildren();
  source.split(token).forEach((s, i) => {
    if (i % 2 === 0) block.append(s);
    else block.append(el('span', /^['"]/.test(s) ? 'str' : /^-/.test(s) ? 'flag' : 'kw', s));
  });
}

function consoleBlock(examples) {
  const bar = el('div', 'bar', icon('terminal'));
  const copy = el('button', 'copy', icon('copy'), 'Copiar');
  const block = el('pre');
  const tabs = Object.entries(examples);
  let timer;
  function reset() {
    clearTimeout(timer);
    copy.replaceChildren(icon('copy'), 'Copiar');
  }
  for (const [label, source] of tabs) {
    const button = el('button', 'tab', label);
    button.onclick = () => {
      for (const tab of bar.querySelectorAll('.tab')) tab.setAttribute('aria-pressed', tab === button);
      highlight(block, source);
      reset();
    };
    bar.append(button);
  }
  bar.querySelector('.tab').click();
  copy.setAttribute('aria-live', 'polite');
  copy.onclick = async () => {
    const source = block.textContent;
    try {
      await navigator.clipboard.writeText(source);
      copy.replaceChildren(icon('check'), 'Copiado');
    } catch {
      const range = document.createRange();
      range.selectNodeContents(block);
      getSelection().removeAllRanges();
      getSelection().addRange(range);
      copy.textContent = 'Seleção pronta';
    }
    timer = setTimeout(reset, 2300);
  };
  bar.append(copy);
  return el('div', 'console', bar, block);
}

const refName = schema => schema?.$ref?.split('/').pop();
function typeOf(schema) {
  const name = refName(schema);
  if (name && Object.hasOwn(schemas, name)) return link(modelHash(name), 'type', name);
  if (schema?.type === 'array') return el('span', '', typeOf(schema.items), '[]');
  return code(schema?.format ?? schema?.type ?? '—');
}

function limits(s) {
  const labels = {minimum: 'mín.', maximum: 'máx.', minLength: 'mín. de caracteres',
    maxLength: 'máx. de caracteres', default: 'padrão', enum: 'valores'};
  return Object.entries(labels).filter(([k]) => Object.hasOwn(s, k))
    .map(([k, label]) => label + ' ' + s[k]).join(' · ');
}

// Valores ilustrativos limitados ao formato dos contratos CRUD gerados.
function sample(s, depth = 0) {
  if (!s || depth > 3) return null;
  if (s.$ref) return sample(schemas[refName(s)], depth + 1);
  if (s.default !== undefined) return s.default;
  if (s.example !== undefined) return s.example;
  if (s.enum?.length) return s.enum[0];
  if (s.type === 'object') return Object.fromEntries(Object.entries(s.properties ?? {})
    .map(([k, field]) => [k, sample(field, depth + 1)]));
  if (s.type === 'array') return [];
  if (s.type === 'boolean') return true;
  if (s.type === 'integer' || s.type === 'number') return s.minimum ?? 0;
  const label = s.format === 'email' ? 'nome@example.org' : 'Exemplo';
  return label.padEnd(Math.min(s.minLength ?? 0, 1024), 'x').slice(0, s.maxLength);
}

function request(op) {
  const query = new URLSearchParams();
  const args = Object.create(null);
  let path = op.path;
  for (const param of op.params) {
    const value = sample(param.schema);
    if (param.in === 'path') path = path.replace('{' + param.name + '}', encodeURIComponent(value));
    if (param.in === 'query') query.set(param.name, value);
    if (['path', 'query'].includes(param.in)) args[param.name] = value;
  }
  const quote = s => "'" + s.replaceAll("'", "'\\''") + "'";
  const url = location.origin + path + (query.size ? '?' + query : '');
  const headers = ['-H ' + quote('Accept: ' + (op.stream ? 'text/event-stream' : 'application/json'))];
  const options = ['baseUrl: ' + JSON.stringify(location.origin)];
  if (op.bearer) {
    headers.push('-H "Authorization: Bearer $TOKEN"');
    options.push('token');
  }
  if (op.tenant) {
    headers.push('-H "X-Tenant-ID: $TENANT"');
    options.push('tenant');
  }
  if (op.body) {
    args.body = sample(op.body);
    headers.push("-H 'Content-Type: application/json'", '--data-raw ' + quote(text(args.body)));
  }
  const curl = ['curl ' + (op.stream ? '-N ' : '') + '-X ' + op.method.toUpperCase() + ' ' + quote(url), ...headers];
  const examples = {cURL: curl.join(' \\\n  ')};
  if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(op.id || '')) {
    examples.TypeScript = [
      "import { createClient } from './sdk.js';",
      'const api = createClient({ ' + options.join(', ') + ' });',
      'await api.' + op.id + '(' + (Object.keys(args).length ? text(args) : '') + ');'
    ].join('\n');
  }
  return consoleBlock(examples);
}

function table(labels, rows) {
  const head = el('thead', '', el('tr', '', ...labels.map(x => el('th', '', x))));
  const body = el('tbody', '', ...rows.map(row =>
    el('tr', '', ...row.map(x => el('td', '', x)))));
  return el('div', 'table', el('table', '', head, body));
}

function model(name, schema) {
  main.append(el('div', 'eyebrow', 'Modelos de dados'), el('h1', '', name));
  if (schema.description) main.append(p(schema.description));
  const fields = Object.entries(schema.properties ?? {});
  if (fields.length) {
    main.append(table(['Campo', 'Tipo', 'Obrigatório', 'Restrições'], fields.map(([key, s]) =>
      [code(key), typeOf(s), schema.required?.includes(key) ? 'Sim' : 'Não', limits(s) || '—'])));
  }
  main.append(h2('Esquema OpenAPI'), consoleBlock({JSON: text(schema)}));
}

function endpoint(op) {
  main.append(el('div', 'eyebrow', 'Referência da API / ', op.group),
    el('h1', 'path', method(op), code(op.path)), p(op.summary || op.id || ''));
  if (op.bearer || op.tenant) {
    main.append(el('div', 'access', link('#autenticacao', '', icon('key'), 'Autenticação'),
      op.role ? code(op.role) : '', op.tenant ? code('X-Tenant-ID') : ''));
  }
  if (op.params.length) {
    main.append(h2('Parâmetros'), table(['Nome', 'Local', 'Tipo', 'Obrigatório', 'Restrições'],
      op.params.map(param => [code(param.name), param.in, typeOf(param.schema),
        param.required ? 'Sim' : 'Não', limits(param.schema ?? {}) || '—'])));
  }
  if (op.body) main.append(h2('Corpo da requisição'), p(typeOf(op.body), ' · application/json'));
  if (op.socket) main.append(h2('WebSocket'), p('Rota alternativa para o fluxo de eventos em ', code(op.socket), '.'));
  main.append(h2('Exemplo de chamada'));
  if (op.method !== 'get') main.append(p('Revise os valores antes de executar este comando em um ambiente de teste.'));
  main.append(request(op));
  main.append(h2('Respostas'), table(['HTTP', 'Descrição', 'Modelo'], Object.entries(op.responses).map(([status, r]) => {
    const content = r.content ?? {};
    const schema = content['application/json']?.schema;
    const type = schema ? typeOf(schema) : code(Object.keys(content)[0] ?? '—');
    return [el('b', status.startsWith('2') ? 'ok' : '', status), r.description ?? '', type];
  })));
}

function auth() {
  const secured = operations.filter(op => op.bearer || op.tenant);
  main.append(el('div', 'eyebrow', 'Guia'), el('h1', '', 'Autenticação'));
  if (!secured.length) main.append(p('O contrato atual não declara autenticação Bearer nem exige identificação de tenant.'));
  if (secured.some(op => op.bearer)) {
    main.append(h2('Token de acesso'),
      p('Obtenha o token com o cliente autorizado no Keycloak. No terminal, defina TOKEN com o valor do access token, sem o prefixo Bearer.'),
      p('Use uma variável segura no cliente TypeScript e passe ', code('token'), ' ao construir o cliente.'),
      p('Uma resposta 401 indica credencial ausente ou inválida. Em caso de 403, confira o papel do cliente e o tenant.'));
  }
  if (secured.some(op => op.tenant)) {
    main.append(h2('Tenant'), p('Defina TENANT com o identificador permitido pelo papel ',
      code('tenant:<id>'), '. Os exemplos o enviam pelo cabeçalho ', code('X-Tenant-ID'),
      '. No SDK, informe a opção ', code('tenant'), '.'));
  }
  main.append(p('Este portal apenas gera exemplos. Ele não solicita nem armazena tokens.'));
  if (secured.length) main.append(h2('Permissões por operação'),
    table(['Operação', 'Papel', 'Tenant'], secured.map(op =>
      [opLink(op), code(op.role || '—'), op.tenant ? 'Sim' : 'Não'])));
}

async function graphql() {
  const viewer = el('section', 'graphql');
  main.append(el('div', 'eyebrow', 'Guia'), el('h1', '', 'GraphQL'),
    p('Envie as operações por ', code('POST /graphql'), '. Consulte o SDL para conferir os campos disponíveis ou ',
      link('#sdk', '', 'gere o SDK TypeScript'), '.'), download('schema.graphql'), viewer);
  try {
    const response = await fetch('/portal/schema.graphql', {redirect: 'error'});
    if (!response.ok) throw new Error('SDL');
    const sdl = await response.text();
    if (/\btype\s+Query\s*\{[^}]*\bararaVersion\s*:\s*String\b/.test(sdl)) {
      const secured = operations.find(op => op.bearer);
      const options = ['baseUrl: ' + JSON.stringify(location.origin)];
      if (secured) {
        options.push('token');
        viewer.append(p('Obtenha o token conforme o guia de ', link('#autenticacao', '', 'autenticação'), '.'));
      }
      viewer.append(h2('Consultar a versão do Arara'), consoleBlock({
        GraphQL: 'query Versao { araraVersion }',
        TypeScript: "import { createClient } from './graphql.js';\nconst api = createClient({ " +
          options.join(', ') + " });\nawait api.query.araraVersion();"
      }));
    }
    viewer.append(h2('Esquema GraphQL'), consoleBlock({SDL: sdl}));
  } catch {
    viewer.replaceChildren(p('O esquema está indisponível. Verifique o acesso ao arquivo schema.graphql.'));
  }
}

function sdk() {
  main.append(el('div', 'eyebrow', 'Guia'), el('h1', '', 'SDKs TypeScript'),
    p('Com a CLI arara instalada, baixe o contrato no diretório do projeto e execute o gerador. O cliente usa Fetch e URL.'));
  function generator(name, kind, file, output) {
    main.append(h2(name), download(file), consoleBlock({Terminal: 'arara sdk ' + kind + ' --input ' + file + ' --out ' + output}),
      p('Para exportar o contrato na raiz da aplicação gerada, use ', code('cargo run -- export ' + kind + ' > ' + file), '.'));
  }
  generator('OpenAPI', 'openapi', 'openapi.json', 'sdk.ts');
  main.append(p('Consulte a aba TypeScript de cada operação para copiar a chamada do cliente. Para rotas protegidas, veja ',
    link('#autenticacao', '', 'Autenticação'), '.'));
  if (meta.graphql) {
    generator('GraphQL', 'graphql', 'schema.graphql', 'graphql.ts');
    main.append(p('O cliente acrescenta ', code('/graphql'), ' à origem. ', link('#graphql', '', 'Ver esquema e consultas'), '.'),
      consoleBlock({TypeScript: "import { createClient } from './graphql.js';\nconst api = createClient({ baseUrl: " +
        JSON.stringify(location.origin) + ' });'}));
  }
}

function home() {
  const summary = el('div', 'summary');
  const chips = el('div', 'chips', el('span', '', 'OpenAPI ' + spec.openapi));
  if (spec.info?.version) chips.prepend(el('span', 'version', 'v' + spec.info.version));
  if (meta.graphql) chips.append(el('span', '', 'GraphQL'));
  summary.append(chips, el('h1', '', meta.title),
    p('Explore as rotas, consulte os modelos de dados e integre a API com os SDKs TypeScript.'));
  const first = operations.find(op => op.method === 'get' && !op.stream && !op.path.includes('{'));
  const actions = el('div', 'actions');
  if (operations.length) actions.append(link((first || operations[0]).hash, 'button primary', 'Explorar API', icon('right')));
  actions.append(link('#sdk', 'button', icon('code'), 'Gerar SDK'));
  summary.append(actions);
  const bird = el('img');
  bird.src = '/portal/flight.svg';
  bird.alt = '';
  main.append(el('section', 'hero', summary, bird));
  if (first) {
    main.append(el('div', 'row', h2('Primeira requisição'), opLink(first)));
    if (first.bearer || first.tenant) {
      const vars = [first.bearer && 'TOKEN', first.tenant && 'TENANT'].filter(Boolean);
      main.append(p('Configure ', code(vars.join(' e ')), ' antes de executar o comando. ', link('#autenticacao', '', 'Ver autenticação')));
    }
    main.append(request(first));
  }
  if (resources.size) {
    main.append(h2('Recursos da API'));
    for (const [name, ops] of resources) {
      const group = el('div', 'collection');
      const title = el('div', 'row', el('h3', '', icon('box'), name), el('small', '', ops.length === 1 ? '1 operação' : ops.length + ' operações'));
      group.append(title);
      for (const op of ops) group.append(link(op.hash, 'endpoint', method(op), code(op.path),
        el('span', '', op.summary || op.id || ''), icon('right')));
      main.append(group);
    }
  } else main.append(p('O contrato atual não declara operações REST.'));
}

function navigation() {
  pages.set('#inicio', {label: 'Início rápido', show: home});
  pages.set('#autenticacao', {label: 'Autenticação', show: auth});
  pages.set('#sdk', {label: 'SDKs TypeScript', keywords: 'OpenAPI ' + (meta.graphql ? 'GraphQL' : ''), show: sdk});
  const routes = $('#operations');
  if (meta.graphql) {
    pages.set('#graphql', {label: 'GraphQL', keywords: 'SDL schema', show: graphql});
    routes.before(link('#graphql', '', icon('model'), 'GraphQL'));
  }
  if (resources.size) routes.append(h2('Referência da API'));
  for (const [name, ops] of resources) {
    const heading = el('summary', '', icon('box'), name, icon('expand'));
    const group = el('details', '', heading);
    group.open = !routes.querySelector('details');
    for (const op of ops) {
      group.append(opLink(op));
      pages.set(op.hash, {label: op.method.toUpperCase() + ' ' + op.path,
        keywords: [op.group, op.id, op.summary, op.role].join(' '), show: () => endpoint(op)});
    }
    routes.append(group);
  }
  const models = $('#models');
  if (Object.keys(schemas).length) models.append(h2('Modelos de dados'));
  for (const [name, schema] of Object.entries(schemas)) {
    const hash = modelHash(name);
    models.append(link(hash, '', icon('model'), name));
    pages.set(hash, {label: name, keywords: 'modelo DTO ' + Object.keys(schema.properties ?? {}).join(' '),
      show: () => model(name, schema)});
  }
}

function parseContract() {
  operations = [];
  schemas = spec.components?.schemas ?? {};
  for (const [path, item] of Object.entries(spec.paths ?? {})) {
    for (const method of ['get', 'post', 'put', 'patch', 'delete']) {
      const def = item[method];
      if (!def) continue;
      const group = def.tags?.[0] ?? 'API';
      const parameters = [...(item.parameters ?? []), ...(def.parameters ?? [])];
      const params = [...new Map(parameters.map(p => [p.in + '/' + p.name, p])).values()];
      const op = {
        hash: '#operacao/' + method + '/' + encodeURIComponent(path), method, path, group, params,
        id: def.operationId, summary: def.summary, role: def['x-keycloak-role'],
        bearer: (def.security ?? spec.security ?? []).some(rule => Object.hasOwn(rule, 'bearerAuth')),
        tenant: params.some(p => p.in === 'header' && p.name.toLowerCase() === 'x-tenant-id'),
        responses: def.responses ?? {}, body: def.requestBody?.content?.['application/json']?.schema,
        stream: !!def.responses?.['200']?.content?.['text/event-stream'], socket: def['x-websocket']
      };
      if (!resources.has(group)) resources.set(group, []);
      resources.get(group).push(op);
      operations.push(op);
    }
  }
}

function menu(open) {
  $('#toggle').setAttribute('aria-expanded', open);
  $('#backdrop').hidden = !open;
  $('#sidebar').inert = mobile.matches && !open;
  main.inert = open;
  document.body.classList.toggle('nav-open', open);
}
function navigate() {
  menu(false);
  if (location.hash === '#conteudo' && main.querySelector('h1')) {
    main.focus();
    return;
  }
  const hash = pages.has(location.hash) ? location.hash : '#inicio';
  for (const a of $('#sidebar').querySelectorAll('a')) {
    if (a.hash === hash) {
      a.setAttribute('aria-current', 'page');
      const group = a.closest('details');
      if (group) group.open = true;
      a.scrollIntoView({block: 'nearest'});
    } else a.removeAttribute('aria-current');
  }
  const page = pages.get(hash);
  document.title = page.label + ' · ' + meta.title + ' · Arara';
  main.replaceChildren();
  page.show();
  main.focus({preventScroll: true});
  window.scrollTo(0, 0);
}

function results() {
  const matches = $('#results');
  const words = normalize(search.value.trim()).split(/\s+/);
  matches.replaceChildren();
  for (const [hash, {label, keywords = ''}] of pages) {
    if (words.every(word => normalize(label + ' ' + keywords).includes(word))) {
      const type = hash.startsWith('#modelo/') ? 'Modelo' : hash.startsWith('#operacao/') ? 'Rota' : 'Guia';
      matches.append(link(hash, '', el('small', '', type), label, icon('right')));
    }
  }
  if (!matches.children.length) matches.append(p('Nenhum resultado. Tente outro termo.'));
  matches.scrollTop = 0;
}

function listen() {
  menu(false);
  mobile.onchange = () => menu(false);
  window.onhashchange = navigate;
  $('#toggle').onclick = () => menu($('#backdrop').hidden);
  $('#backdrop').onclick = () => menu(false);
  $('#dismiss').onclick = () => dialog.close();
  $('#search').onclick = () => {
    menu(false);
    search.value = '';
    results();
    dialog.showModal();
    search.focus();
  };
  search.oninput = results;
  search.onkeydown = event => {
    if (event.key === 'Enter') $('#results a')?.click();
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      $('#results a')?.focus();
    }
  };
  document.addEventListener('click', event => {
    const a = event.target.closest('a');
    if (a || !event.target.closest('#downloads')) $('#downloads').open = false;
    if (a) {
      menu(false);
      dialog.close();
      if (a.hash && a.hash === location.hash) main.focus();
    }
  });
  document.addEventListener('keydown', event => {
    if (event.key === 'Escape') {
      if (dialog.open) {
        event.preventDefault();
        dialog.close();
      }
      $('#downloads').open = false;
      if (!$('#backdrop').hidden) {
        menu(false);
        $('#toggle').focus();
      }
    }
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
      event.preventDefault();
      $('#search').click();
    }
  });
}

async function contract(file) {
  const response = await fetch('/portal/' + file, {redirect: 'error'});
  if (!response.ok) throw new Error(file);
  return response.json();
}
async function init() {
  [meta, spec] = await Promise.all([contract('meta.json'), contract('openapi.json')]);
  $('#downloads a[download="schema.graphql"]').hidden = !meta.graphql;
  parseContract();
  navigation();
  listen();
  navigate();
}
init().catch(() => {
  main.replaceChildren(el('h1', '', 'Contrato indisponível'),
    p('Verifique o acesso ao ', download('openapi.json'), ' e recarregue a página.'));
});
