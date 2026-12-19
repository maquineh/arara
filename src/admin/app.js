'use strict';
const $ = id => document.getElementById(id);
const icons = {
  flow:'M3 3h6v6H3zM15 15h6v6h-6zM9 6h7q2 0 2 2v3M15 18H8q-2 0-2-2v-3',
  grid:'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  pulse:'M2 12h5l3-9 4 18 3-9h5',
  nodes:'M9 2h6v6H9zM2 16h6v6H2zM16 16h6v6h-6zM12 8v4M5 16v-4h14v4',
  clock:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 6v6l4 2',
  waves:'M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14M8 8a6 6 0 0 0 0 8M16 8a6 6 0 0 1 0 8M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
  exit:'M10 3H4v18h6M15 7l5 5-5 5M20 12H9',
  layers:'M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5',
  box:'M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10M8 4l9 5',
  right:'M9 5l7 7-7 7',
  lock:'M5 10h14v11H5zM8 10V7a4 4 0 1 1 8 0v3M12 14v3',
  refresh:'M21 5v6h-6M3 19v-6h6M21 11a9 9 0 0 0-16-5M3 13a9 9 0 0 0 16 5',
  pause:'M7 5h3v14H7zM14 5h3v14h-3z',
  play:'M6 4v16l13-8z',
  warn:'M10.3 4a2 2 0 0 1 3.4 0l8.2 14a2 2 0 0 1-1.7 3H3.8a2 2 0 0 1-1.7-3zM12 9v4M12 17v.1',
  server:'M3 3h18v7H3zM3 14h18v7H3zM7 6v1M7 17v1',
  arrows:'M3 7h17l-4-4M21 17H4l4 4',
};
function node(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
}
function svg(tag, attributes) {
  const n = document.createElementNS('http://www.w3.org/2000/svg',tag);
  for (const [name, value] of Object.entries(attributes)) n.setAttribute(name,value);
  return n;
}
function icon(key, i = node('i')) {
  const s = svg('svg',{viewBox:'0 0 24 24', 'aria-hidden':'true'});
  s.append(svg('path',{d: icons[key]}));
  i.replaceChildren(s);
  return i;
}
document.querySelectorAll('[data-icon]').forEach(i => icon(i.dataset.icon,i));
const format = n => n.toLocaleString('pt-BR',{maximumFractionDigits:2});
const ms = n => (n > 0 && n < 0.01 ? '< 0,01' : format(n))+' ms';
const badge = (text, cls='') => node('span','badge '+cls,text);
const empty = msg => node('p','empty',msg);
const notes = {
  instancias:'Indicadores HTTP das réplicas ativas desta aplicação',
  operacoes:'Tráfego desta instância, entrega de eventos e andamento das sagas',
  geral:'Métricas e atividade desta instância',
  http:'Contadores desde a inicialização. Erros correspondem a respostas 5xx.',
  servicos:'Registro de instâncias e estado dos circuitos locais por serviço.',
  cron:'Horários em UTC. Pausar ou retomar afeta apenas esta instância.',
  eventos:'Publicações no Redis e eventos recebidos de outras instâncias.',
};
let token = '', data = null, automatic = true, busy = false, updated = null, view, generation = 0;
function section() {
  const key = location.hash.slice(1);
  view = Object.hasOwn(notes,key) ? key : 'geral';
  for (const a of document.querySelectorAll('[data-view]')) {
    if (a.dataset.view === view) {
      a.setAttribute('aria-current','page');
      $('heading').textContent = a.textContent;
    } else a.removeAttribute('aria-current');
  }
  $('subtitle').textContent = notes[view];
  document.querySelector('.panels').classList.toggle('expanded',view !== 'geral');
  document.querySelectorAll('[data-in]').forEach(s => s.hidden = !s.dataset.in.split(' ').includes(view));
  if (data) render();
}
function chart() {
  if (!data || $('traffic').hidden) return;
  plotHistory($('chart'),data.http.history,0);
}
function plotHistory(target, history, age) {
  const w = Math.max(230,target.clientWidth-36), h = view === 'http' ? 290 : 194;
  const l = 34, r = w-11, t = 12, b = h-27;
  const ceiling = Math.max(4,Math.ceil(Math.max(...history)/4)*4);
  const plot = svg('svg',{width:w,height:h,role:'img','aria-label':'Requisições por segundo. Pico de '+Math.max(...history)+(age?'. Último intervalo há '+age+' s.':'. Último segundo parcial.')});
  const grad = svg('linearGradient',{id:target.id+'Area',x1:0,y1:0,x2:0,y2:1});
  for (const [offset,opacity] of [[0,.26],[1,.015]]) grad.append(svg('stop',{offset,'stop-color':'#00ad9a','stop-opacity':opacity}));
  plot.append(grad);
  function label(x,y,txt,align) {
    const n = svg('text',{x,y,'text-anchor':align});
    n.textContent = txt;
    plot.append(n);
  }
  for (let i=0;i<=4;i++) {
    const y = b-(b-t)*i/4;
    label(l-10,y+4,format(ceiling*i/4),'end');
    plot.append(svg('path',{d:'M'+l+' '+y+'H'+r,stroke:'#dce6ec','stroke-dasharray':'3 4'}));
  }
  const span=age?Math.max(1,history.length-1):60;
  const x = seconds => r - seconds/span*(r-l);
  const ticks=Math.min(span,w<420?3:6);
  for (let tick=ticks;tick>=0;tick--) {
    const s=Math.round(span*tick/ticks);
    label(x(s),h-5,s+age ? '−'+(s+age)+' s' : 'agora',s===0?'end':s===span?'start':'middle');
  }
  const points = history.map((n,i)=>[x(history.length-1-i),b-n/ceiling*(b-t)]);
  const line = 'M'+points.join(' L');
  const y = points.at(-1)[1];
  plot.append(svg('path',{d:line+' V'+b+' H'+points[0][0]+' Z',fill:'url(#'+target.id+'Area)'}),
              svg('path',{d:line,stroke:'#00a28f','stroke-width':2.5,'stroke-linejoin':'round',fill:'none'}),
              svg('circle',{cx:r,cy:y,r:5,fill:'#00a28f',stroke:'#fff','stroke-width':2}));
  points.forEach(([cx,cy],i) => {
    const point = svg('rect',{x:Math.max(l,cx-(r-l)/(span*2)),y:t,width:(r-l)/span*(cx===l||cx===r?0.5:1),height:b-t,fill:'transparent'});
    const title = svg('title',{});
    const ago = history.length-1-i+age;
    title.textContent = (ago ? 'Há '+ago+' s' : 'Segundo em curso')+' · '+history[i]+' req.';
    point.append(title);
    plot.append(point);
  });
  target.replaceChildren(plot);
}
function metric(title, value, hint, symbol) {
  const k = node('div','kpi'), top = node('div');
  top.append(icon(symbol),title);
  k.append(top,node('b','',value),node('small','',hint));
  return k;
}
function row(image, name, sub, state) {
  const n = node('div','row'), text = node('div');
  text.append(node('b','',name),node('small','',sub));
  n.append(icon(image),text,state);
  return n;
}
function services() {
  const list = $('serviceList');
  list.replaceChildren();
  const states = {closed:['Fechado',''],open:['Aberto','bad'],half_open:['Em teste','warn']};
  for (const svc of data.services.slice(0,view==='geral'?3:undefined)) {
    const [label,color] = states[svc.state] || ['Indefinido','off'];
    const total = svc.instances + (svc.instances === 1 ? ' instância' : ' instâncias');
    const desc = total + (view==='geral'?'':' · '+svc.failures+' falha(s) do circuito');
    list.append(row('server',svc.name,desc,badge('Circuito '+label.toLowerCase(),color)));
  }
  if (!list.children.length) {
    const msg = {disabled:'Descoberta de serviços desativada.',unavailable:'Registro de serviços indisponível.'};
    list.append(empty(msg[data.discovery] || 'Nenhum serviço registrado.'));
  }
}
function routes(http) {
  const table = $('routeList');
  table.replaceChildren();
  const sorted = [...http.routes].sort((a,b) => b.requests-a.requests);
  for (const route of sorted.slice(0,view==='geral'?4:undefined)) {
    const tr=node('tr'), name=node('td');
    name.append(node('span','verb'+(route.method==='GET'?'':' write'),route.method),node('code','',route.route));
    tr.append(name,node('td','',format(route.requests)),node('td','',ms(route.avg_ms)),node('td','',format(route.errors)));
    table.append(tr);
  }
  if (!sorted.length) {
    const tr=node('tr'), td=node('td','empty','Aguardando a primeira requisição da aplicação.');
    td.colSpan=4;
    tr.append(td);
    table.append(tr);
  }
}
function tasks() {
  const list = $('jobList');
  const focused = list.contains(document.activeElement) ? document.activeElement.dataset.job : null;
  list.replaceChildren();
  for (const j of data.jobs.slice(0,view==='geral'?3:undefined)) {
    const status = j.paused ? badge('Pausada','warn') : j.running ? badge('Executando') : badge('Ativa');
    let desc = j.schedule+' · UTC';
    if (view==='cron') {
      desc += ' · '+format(j.runs)+' execuções · '+format(j.failures)+' falhas';
      if (j.next_run) desc += ' · Próxima em '+new Date(j.next_run).toLocaleString('pt-BR',{timeZone:'UTC'})+' UTC';
    }
    const item = row('clock',j.name,desc,status);
    if (data.write) {
      const btn = node('button');
      btn.dataset.job = j.name;
      btn.title = (j.paused ? 'Retomar ' : 'Pausar ')+j.name+' nesta instância';
      btn.setAttribute('aria-label',btn.title);
      btn.append(icon(j.paused?'play':'pause'));
      btn.onclick = () => load('/cron/'+encodeURIComponent(j.name)+(j.paused?'/resume':'/pause'));
      item.append(btn);
    }
    list.append(item);
  }
  if (!data.jobs.length) list.append(empty('Nenhuma tarefa agendada nesta instância.'));
  if (focused) Array.from(list.querySelectorAll('button')).find(b=>b.dataset.job===focused)?.focus({preventScroll:true});
}
function events() {
  const bus = data.events, list = $('eventList');
  $('busState').replaceChildren(!bus ? badge('Desativado','off') : bus.connected ? badge('Redis conectado') : badge('Reconectando','warn'));
  list.replaceChildren();
  if (!bus) {
    list.append(node('p','','A distribuição de eventos via Redis está desativada.'));
    return;
  }
  for (const [key,title] of Object.entries({published:'Publicados',received:'Recebidos',failures:'Falhas',rejected:'Rejeitados',reconnects:'Reconexões'})) {
    const stat=node('div');
    stat.append(node('small','',title),node('b','',format(bus[key])));
    list.append(stat);
  }
}
function render() {
  const {http,uptime} = data;
  const duration = uptime<60 ? uptime+' s' : (uptime>=3600 ? Math.floor(uptime/3600)+' h ' : '')+Math.floor(uptime/60%60)+' min';
  $('service').textContent=data.service;
  $('version').textContent='v'+data.version;
  $('uptime').textContent='Em execução há '+duration;
  $('mode').textContent=data.write?'Acesso de operação':'Somente leitura';
  $('stamp').textContent='Atualizado às '+updated.toLocaleTimeString('pt-BR');
  const history = http.history.slice(0,-1);
  const rate = history.reduce((a,b)=>a+b,0)/Math.max(1,history.length);
  $('kpis').replaceChildren(
    metric('Requisições',format(http.requests),'Desde o início','arrows'),
    metric('Tráfego',format(rate)+' req/s','Média da janela','pulse'),
    metric('Latência média',ms(http.avg_ms),format(http.in_flight)+' em andamento','clock'),
    metric('Taxa de erros',format(100*http.errors/Math.max(1,http.requests))+'%',format(http.errors)+' respostas 5xx','warn')
  );
  chart();
  services();
  routes(http);
  tasks();
  events();
  $('receiver').hidden=!data.cluster;
  $('receiver').textContent=data.cluster?.id||'';
  if(view === 'instancias') renderCluster();
  if(view === 'operacoes') operations();
}
function live() {
  $('auto').replaceChildren(icon(automatic?'pause':'play'),automatic?'A cada 5 s':'Retomar');
  $('auto').title = automatic?'Pausar atualizações':'Retomar atualizações';
  $('connection').className = 'badge'+(automatic?'':' off');
  $('connection').textContent = automatic?'Ao vivo':'Pausado';
}
function exit(message='') {
  generation++;
  token='';
  data=null;
  busy=false;
  $('secret').value='';
  $('shell').hidden=true;
  $('login').hidden=false;
  $('error').textContent=message;
  $('signin').querySelector('button').disabled=false;
  for (const id of ['kpis','serviceList','jobList','routeList','eventList','chart','service','busState','uptime','mode','stamp']) $(id).replaceChildren();
  clearOperations();
  clearCluster();
  $('notice').replaceChildren();
  $('secret').focus();
}
async function request(path, method) {
  const headers={Authorization:'Bearer '+token};
  if (path==='/outbox/retry' && method==='POST') headers['X-Arara-Confirm']='retry-dead';
  const res = await fetch('/admin/api'+path,{
    method,headers,credentials:'omit',cache:'no-store',
    redirect:'error',signal:AbortSignal.timeout(8000)
  });
  if (!res.ok) throw new Error(String(res.status));
  return res;
}
async function load(action) {
  if (!token || busy) return;
  busy=true;
  const current=generation;
  $('refresh').disabled=true;
  $('retryDead').disabled=true;
  $('signin').querySelector('button').disabled=true;
  try {
    let requeued;
    if (action) {
      const result = await request(action,'POST');
      if (action==='/outbox/retry') requeued=(await result.json()).requeued;
    }
    if (current !== generation) return;
    const response = await request('/overview','GET');
    const snapshot = await response.json();
    if (current !== generation) return;
    data=snapshot;
    updated=new Date();
    $('secret').value='';
    $('login').hidden=true;
    $('shell').hidden=false;
    $('notice').hidden=true;
    live();
    section();
    if (requeued!==undefined) {
      $('notice').textContent='Eventos recolocados na fila: '+format(requeued)+'.';
      $('notice').hidden=false;
    }
  } catch(e) {
    if (current !== generation) return;
    if (e.message==='401') return exit('Token inválido ou expirado. Entre novamente.');
    if (e.message==='403') return exit('Seu token não permite esta operação.');
    if (!data) return exit('Não foi possível consultar o painel. Confira a conexão.');
    $('notice').textContent=action?'Não foi possível confirmar a alteração. Atualize o painel.':'Falha na atualização. Os dados abaixo são da última consulta.';
    $('notice').hidden=false;
    $('connection').className='badge warn';
    $('connection').textContent='Sem atualização';
  } finally {
    if (current===generation) busy=false;
    $('refresh').disabled=false;
    $('retryDead').disabled=false;
    $('signin').querySelector('button').disabled=false;
  }
}
$('signin').onsubmit=e=>{
  e.preventDefault();
  token=$('secret').value.trim();
  if (!token) return exit('Informe o token de acesso.');
  automatic=true;
  load();
};
$('logout').onclick=$('mobileExit').onclick=()=>exit();
$('refresh').onclick=()=>load();
$('auto').onclick=()=>{automatic=!automatic;live();if(automatic) load();};
window.addEventListener('hashchange',section);
window.addEventListener('resize',()=>{chart(); if (view==='instancias' && data) renderCluster();});
window.addEventListener('pagehide',()=>exit());
setInterval(()=>{if(automatic && data && !document.hidden && !$('retryDialog').open) load();},5000);
