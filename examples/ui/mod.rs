//! Interface da demonstração. Os dados do usuário só são inseridos como texto.
use axum::{Router, http::header, response::Html, routing::get};

pub fn router(demo: bool) -> Router {
    let mode = if demo {
        "Demonstração local"
    } else {
        "Provedores configurados"
    };
    Router::new()
        .route(
            "/",
            get(move || async move {
                // Preserve o Origin dos formulários locais sem enviar Referer ao IdP.
                (
                    [(header::REFERRER_POLICY, "same-origin")],
                    Html(
                        PAGE.replace("@mode@", mode)
                            .replace("@demo@", if demo { "true" } else { "false" })
                            .replace("@version@", env!("CARGO_PKG_VERSION")),
                    ),
                )
            }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("style.css"),
                )
            }),
        )
        .route(
            "/demo.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    SCRIPT,
                )
            }),
        )
}

const PAGE: &str = r##"<!doctype html>
<html lang="pt-BR">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Entrar no Arara</title>
  <link rel="stylesheet" href="/style.css">
  <script src="/demo.js" defer></script>
</head>
<body data-demo="@demo@">
<header>
  <div class="brand"><svg width="35" height="35" viewBox="0 0 40 40" aria-hidden="true">
    <path fill="#ed5232" d="M3 37V19A17 17 0 0 1 32 7L3 37Z"/>
    <path fill="#f5b635" d="M33 8q7 7 1 17l-9-9Z"/>
    <path fill="#007763" d="M6 37 24 18Q25 35 6 37Z"/>
    <circle fill="white" cx="22" cy="9" r="4"/><circle cx="22" cy="9" r="2"/>
  </svg>Arara</div>
  <span class="mode">@mode@</span>
</header>
<main>
  <div class="art" aria-hidden="true">
    <svg viewBox="0 0 520 580" preserveAspectRatio="xMidYMid slice">
      <defs>
        <linearGradient id="sky" x2="0" y2="1"><stop stop-color="#88d2bf"/><stop offset=".61" stop-color="#f5eabc"/></linearGradient>
        <linearGradient id="chest" x1=".9" y1="0" x2=".2" y2="1"><stop stop-color="#ff6433"/><stop offset=".5" stop-color="#f33926"/><stop offset="1" stop-color="#a82024"/></linearGradient>
        <path id="leaf" d="M0 0Q36-58 137-17Q66 14 0 0"/>
        <g id="palm">
          <path fill="none" stroke="currentColor" stroke-width="5" d="M0 0Q18-131 174-255"/>
          <path fill="currentColor" d="M140-225q51-27 117 3-69-16-128 10 108-12 136 45-80-44-154-28 109-8 140 63-73-50-158-45 117 13 127 82-46-47-147-60 109 35 112 98-34-49-130-74 88 38 82 108Q92-70 35-98q67 59 50 117-17-58-66-88l35-70Z"/>
          <path fill="currentColor" d="M146-229q18-42 65-59-94 15-134 128 17-100 36-106-49 37-57 137-2-66-17-94-18 60 3 114-47-89-58-86 6 76 48 100-62-36-85-34 37 51 76 63Z"/>
        </g>
      </defs>
      <path fill="url(#sky)" d="M0 0h520v580H0z"/>
      <circle fill="#ffe389" cx="305" cy="184" r="133"/>
      <path fill="#fff6d7" opacity=".8" d="M72 204q20-17 35-12 12-22 33-4 30-8 62 16ZM357 255q17-21 38-12 28-27 52 4 34-5 45 8Z"/>
      <path stroke="#286357" stroke-width="3" fill="none" stroke-linecap="round" d="M370 106q12 0 18 7 2-10 15-16m-6 38q8-2 14 4 2-8 9-11M123 236q11-2 17 5 0-5 11-11"/>
      <path fill="#8ec6a3" d="M0 279Q49 235 117 284T262 289 383 296Q480 228 520 252V580H0Z"/>
      <path fill="#54a48a" d="M0 284Q100 319 166 318T299 344L370 326Q436 328 520 285V580H0Z"/>
      <path fill="#c6e3c4" d="M0 373Q93 339 253 344T520 330V580H0Z"/>
      <path fill="#79c6af" d="M0 363Q136 337 330 352L95 368 315 384 433 368 520 371V580H0Z"/>
      <path stroke="#ffeab3" stroke-width="4" stroke-linecap="round" d="M335 360h40m6 0h16m-40 7h74m-100 10h47m-13 12h-77M108 367h64m-31 8h33"/>
      <use href="#palm" color="#347d67" transform="translate(-15 372) rotate(-50) scale(.72)"/>
      <use href="#palm" color="#347d67" transform="translate(526 405) scale(-.58 .58) rotate(-48)"/>
      <use href="#palm" color="#07554e" transform="translate(-52 12) rotate(99) scale(.87)"/>
      <use href="#palm" color="#0c5d55" transform="translate(514 -38) scale(-.69 .69) rotate(79)"/>
      <path fill="#18483c" d="M0 412Q330 453 520 368V420Q252 460 0 445Z"/>
      <path fill="none" stroke="#428763" stroke-width="6" d="M0 409Q300 460 520 368"/>
      <path fill="#173f59" d="M208 335Q145 455 52 594L90 595Q205 470 242 360Z"/>
      <path fill="#2179ad" d="M197 356 132 552Q201 464 253 347Z"/>
      <path fill="#d52d22" d="M191 343Q163 452 77 586Q206 462 243 360Z"/>
      <path fill="#173536" d="M237 375h16l-7 43q18-7 31 16-23-15-43 1l-8-4q-8-18 7-17ZM280 373l17-9-4 49q14-4 24 16-27-14-34 1l-13-4q0-12 12-13Z"/>
      <path fill="url(#chest)" d="M182 327c-2-61 5-111 36-154-14-82 98-112 128-41 14 31-12 58-14 75-3 39 29 78 1 142-16 37-45 51-98 42Z"/>
      <path fill="#fff5d9" d="M257 154q-7-26 29-35 36-6 56 17l-6 43q-37 17-57-2Z"/>
      <path stroke="#ef7752" stroke-width="2" fill="none" d="M269 155q31 23 59 12m-52-5q23 25 51 13"/>
      <circle cx="297" cy="145" r="11" fill="#e8b957"/><circle cx="297" cy="145" r="7.5" fill="#102e33"/><circle cx="300" cy="142" r="2.6" fill="white"/>
      <path fill="#103137" d="M332 138q49 12 25 59-22 18-39-11Z"/>
      <path fill="#fff1cb" d="M328 129q73 2 47 82-6-28-34-34-18-5-13-48Z"/>
      <path fill="#15383d" d="M356 162q29 9 19 49-8-27-32-33Z"/>
      <path fill="#ff7840" d="M222 146q10-59 77-48-59 3-77 48Z"/>
      <path fill="#154a82" d="M225 211q-39 36-67 149L105 481q92-62 148-168Z"/>
      <path fill="#1388b2" d="M212 239q-48 37-67 121l-31 89q59-44 86-111l-44 92q76-59 104-141Z"/>
      <path fill="#0d647d" d="m148 411 56-111-34 87 75-102q-42 90-97 126Z"/>
      <path fill="#0c9d7b" d="M168 273q43-63 88-34l11 33q-8 54-44 77l5-30q-37 41-52 44l13-36-37 33Z"/>
      <path fill="#ffc633" d="M169 248q14-31 69-37 73 14 13 93l-3-21q-17 27-43 36l8-27q-31 32-54 39Z"/>
      <path fill="#ff4f2a" d="M162 293q7-73 61-100c31-15 77 19 42 68l-7-23q-11 32-44 47l10-38q-30 36-62 46Z"/>
      <path fill="#ce3128" d="M163 293q21-24 43-34l-5 9 23-21q-29 38-61 46Zm51-8 14-31 13-9-4 14 21-21q-12 31-44 47Z"/>
      <path fill="#ff8247" d="M199 226q21-42 63-18-33-4-63 18Z"/>
      <path fill="#176756" d="M382 580Q392 420 520 331v249ZM0 382Q92 466 101 580H0Z"/>
      <g fill="#0c4e43">
        <use href="#leaf" transform="translate(10 582) rotate(-102) scale(1.4)"/>
        <use href="#leaf" transform="translate(3 591) rotate(-66) scale(1.2)"/>
        <use href="#leaf" transform="translate(485 568) rotate(-98) scale(1.45)"/>
        <use href="#leaf" transform="translate(488 585) rotate(-122) scale(1.4)"/>
        <use href="#leaf" transform="translate(481 594) rotate(-148) scale(1.4)"/>
        <use href="#leaf" transform="translate(491 591) rotate(-58) scale(1.1)"/>
      </g>
      <use href="#palm" color="#073e3c" transform="translate(511 636) scale(-.85 .85) rotate(-8)"/>
      <use href="#palm" color="#073e3c" transform="translate(-32 627) rotate(28) scale(.56)"/>
    </svg>
  </div>
  <section aria-labelledby="title">
    <div class="eyebrow">OpenID Connect</div>
    <h1 id="title">Entrar no Arara</h1>
    <p id="intro" role="status">Consultando provedores…</p>
    <noscript>Ative o JavaScript para usar esta demonstração.</noscript>
    <div id="providers"></div>
    <div id="actions"></div>
    <div id="check" hidden>
      <button type="button" id="test">
        <svg width="18" height="18" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
          <rect x="3.5" y="8" width="13" height="10" rx="2"/><path d="M6 8V6a4 4 0 0 1 8 0v2m-4 4v3"/>
        </svg>Testar rota protegida
      </button>
      <div id="result" role="status"></div>
    </div>
  </section>
</main>
<footer><span>Arara v@version@</span><span>Microframework em Rust</span></footer>
<svg class="icons" aria-hidden="true" width="0" height="0">
  <defs>
    <symbol id="i-aurora" viewBox="0 0 28 28">
      <path fill="#ff6741" d="M4 20a10 10 0 0 1 20 0Z"/>
      <path stroke="#d95124" stroke-width="2.1" stroke-linecap="round" d="M3 23h22M14 3v3M4 7l2 2m18-2-2 2"/>
    </symbol>
    <symbol id="i-rio" viewBox="0 0 28 28">
      <path fill="none" stroke="#1576c1" stroke-width="3.2" stroke-linecap="round" d="M3 9q5-5 11 0t11 0M3 15q5-5 11 0t11 0M3 21q5-5 11 0t11 0"/>
    </symbol>
    <symbol id="i-provider" viewBox="0 0 28 28" fill="none" stroke="currentColor" stroke-width="2">
      <circle cx="14" cy="9" r="5"/><path d="M4 25v-2a10 7 0 0 1 20 0v2"/>
    </symbol>
  </defs>
</svg>
</body>
</html>"##;

const SCRIPT: &str = r#"
'use strict';
const byId = id => document.getElementById(id);
const demo = document.body.dataset.demo === 'true';
const labels = new Map(Object.entries({
  aurora:'Aurora', rio:'Rio', google:'Google', gitlab:'GitLab', govbr:'gov.br',
  oidc:'OpenID Connect', legado:'OpenID 2.0'
}));
const label = id => labels.get(id) || id;
function element(tag, text = '', className = '') {
  const el = document.createElement(tag);
  el.textContent = text;
  el.className = className;
  return el;
}
function icon(id) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns,'svg');
  svg.setAttribute('aria-hidden','true');
  const use = document.createElementNS(ns,'use');
  use.setAttribute('href','#i-' + (['aurora','rio'].includes(id) ? id : 'provider'));
  svg.append(use);
  return svg;
}
function post(action, token, button) {
  const form = element('form');
  form.method = 'post';
  form.action = action;
  const csrf = element('input');
  csrf.type = 'hidden';
  csrf.name = 'csrf_token';
  csrf.value = token;
  form.append(csrf, button);
  return form;
}

function render(names, session) {
  const providers = byId('providers');
  if (names.includes('legado')) document.querySelector('.eyebrow').textContent = 'Acesso federado';
  if (!names.length) {
    byId('intro').textContent = 'Nenhum provedor configurado. Confira as variáveis de ambiente do servidor.';
    return;
  }
  if (session) {
    document.title = 'Minha conta · Arara';
    byId('title').textContent = 'Minha conta';
    const all = names.every(n => session.providers.includes(n));
    byId('intro').textContent = 'Você entrou com ' + label(session.provider) + '. ' +
      (all ? 'Todos os provedores estão vinculados.' : 'Vincule outro provedor para entrar na mesma conta.');
    const details = element('details');
    details.append(element('summary', 'ID da conta'), element('code', session.user_id));
    byId('actions').append(details, post('/auth/logout', session.csrf_token, element('button','Sair','logout')));
  } else {
    byId('intro').textContent = demo
      ? 'Escolha uma identidade fictícia para testar o login e a vinculação de contas.'
      : 'Escolha um provedor de identidade para continuar.';
  }

  for (const id of names) {
    const base = '/auth/' + encodeURIComponent(id);
    if (session?.providers.includes(id)) {
      const row = element('div', '', 'option linked');
      row.append(icon(id), element('span',label(id)), element('small','Vinculado'));
      providers.append(row);
    } else {
      const button = element(session ? 'button' : 'a', '', 'option');
      button.append(icon(id), element('span', (session ? 'Vincular ' : 'Entrar com ') + label(id)));
      if (session) {
        providers.append(post(base + '/link', session.csrf_token, button));
      } else {
        button.href = base + '/login';
        providers.append(button);
      }
    }
  }
  byId('check').hidden = false;
}

async function init() {
  const options = {cache:'no-store', redirect:'error'};
  const [providers, me] = await Promise.all([fetch('/auth/providers', options), fetch('/auth/me', options)]);
  if (!providers.ok || (!me.ok && me.status !== 401)) throw new Error();
  render(await providers.json(), me.ok ? await me.json() : null);
}

byId('test').addEventListener('click', async () => {
  const test = byId('test');
  const result = byId('result');
  test.disabled = true;
  result.textContent = 'Consultando /privado…';
  try {
    const response = await fetch('/privado', {cache:'no-store', redirect:'error'});
    const status = 'GET /privado · ' + response.status + ' ';
    if (response.ok) {
      result.textContent = status + '· Acesso permitido';
      const details = element('details');
      details.append(element('summary','Ver resposta'),element('pre',JSON.stringify(await response.json(),null,2)));
      result.append(details);
    } else {
      result.textContent = status + (response.status === 401 ? '· Faça login para acessar.' : '· Acesso negado.');
    }
  } catch {
    result.textContent = 'Não foi possível testar a rota. Tente de novo.';
  } finally {
    test.disabled = false;
  }
});

init().catch(() => {
  byId('intro').textContent = 'Não foi possível consultar sua sessão.';
  const retry = element('a','Tentar novamente','option');
  retry.href = '/';
  byId('actions').append(retry);
});
window.addEventListener('pageshow', event => { if (event.persisted) location.reload(); });
"#;
