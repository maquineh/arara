// Apenas a lista é filtrada. Indicadores e gráficos mantêm o conjunto de réplicas ativas.
function clearCluster() {
  $('instanceFilter').value='all';
  $('instanceSearch').value='';
  for (const id of ['receiver','clusterNotice','clusterMetrics','clusterWindow','clusterChart','clusterShare','instanceList','clusterPolicy']) {
    $(id).replaceChildren();
  }
}

function clusterTraffic(active) {
  const target=$('clusterChart');
  // Alinha o último segundo completo à idade da amostra mais antiga.
  const age=Math.max(0,...active.map(i=>i.age))+1;
  const values=[];
  for (let i=0;i<59;i++) {
    let seen=false, sum=0;
    for (const item of active) {
      const at=item.history.length-1-(age-item.age)-i;
      if (at<0) continue;
      seen=true;
      sum+=item.history[at];
    }
    if (!seen) break;
    values.unshift(sum);
  }
  $('clusterWindow').textContent='Requisições por segundo';
  if (!values.length) {
    target.replaceChildren(empty('Aguardando a próxima amostra de tráfego.'));
    return;
  }
  plotHistory(target,values,age);
}

function trafficShare(active,total) {
  const target=$('clusterShare');
  if (!total) {
    target.replaceChildren(empty('Ainda não há requisições nas instâncias ativas.'));
    return;
  }
  const parts = active.slice().sort((a,b)=>b.requests-a.requests);
  if (parts.length>5) parts.push({id:'Outras',requests:parts.splice(4).reduce((n,r)=>n+r.requests,0)});
  const colors=['#009e8b','#4979de','#8a66db','#efa344','#88a9bc'];
  const figure=svg('svg',{viewBox:'0 0 144 144','aria-hidden':'true'});
  const labels=node('div','cluster-legend');
  let offset=0;
  parts.forEach((item,i)=>{
    const pct=item.requests*100/total;
    const gap=Math.min(0.65,pct/4);
    const arc=svg('circle',{cx:72,cy:72,r:57,fill:'none',stroke:colors[i],
      'stroke-width':19,pathLength:100,transform:'rotate(-90 72 72)',
      'stroke-dasharray':(pct===100?100:pct-gap)+' 100','stroke-dashoffset':-offset});
    offset+=pct;
    figure.append(arc);
    const line=node('div');
    const dot=svg('svg',{width:10,height:10,'aria-hidden':'true'});
    dot.append(svg('circle',{cx:5,cy:5,r:4.5,fill:colors[i]}));
    const id=node('span','',item.id);
    id.title=item.id;
    line.append(dot,id,node('b','',format(pct)+'%'));
    labels.append(line);
  });
  for (const [y,size,weight,label] of [[74,25,650,active.length],[91,11,500,active.length===1?'instância':'instâncias']]) {
    const text=svg('text',{x:72,y,'text-anchor':'middle','font-size':size,'font-weight':weight,
      fill:size===11?'#637487':'#18293e'});
    text.textContent=label;
    figure.append(text);
  }
  target.replaceChildren(figure,labels);
}

function renderInstances() {
  const filter=$('instanceFilter').value;
  const query=$('instanceSearch').value.trim().toLowerCase();
  const items=(data?.cluster?.instances||[]).filter(i=>
    (filter==='all'||(filter==='local'?i.local:i.status===filter)) && i.id.toLowerCase().includes(query));
  const rows=items.map(item=>{
    const id=node('div','instance-id');
    const name=node('code','',item.id);
    name.title=item.id;
    id.append(name);
    if (item.local) id.append(badge('Local','blue'));
    const status=item.status==='active'?badge('Ativa'):badge('Atrasada','warn');
    const seconds=item.uptime;
    const duration=seconds<60?seconds+' s':(seconds>=3600?Math.floor(seconds/3600)+' h ':'')+Math.floor(seconds/60%60)+' min';
    return [id,status,'v'+item.version,duration,format(item.requests),
            item.requests?ms(item.avg_ms):'—',format(item.errors),item.age?item.age+' s':'Agora'];
  });
  $('instanceList').replaceChildren(rows.length?
    grid(['Instância','Estado','Arara','Em execução','Requisições','Latência média','Erros 5xx','Último sinal'],rows):
    empty('Nenhuma instância para este filtro.'));
}

function renderCluster() {
  const c=data.cluster;
  const notice=$('clusterNotice');
  const disabled=!c||c.unavailable;
  $('clusterBody').hidden=disabled;
  notice.hidden=false;
  if (disabled) {
    notice.textContent=c?'Registro de instâncias indisponível. A visão geral continua mostrando dados locais.':
      'Monitoramento multi-instância desativado. Configure ARARA_ADMIN_CLUSTER=1 e ARARA_REDIS_URL no servidor.';
    return;
  }
  if (!c.instances.some(i=>i.local)) {
    notice.textContent=c.instances.length>=c.limit?'O grupo atingiu o limite de instâncias. Esta réplica está fora dos totais.':
      'Aguardando o primeiro sinal desta instância.';
  } else notice.hidden=true;
  const active=c.instances.filter(i=>i.status==='active');
  const errorRate=c.requests?format(c.errors*100/c.requests)+'%':'—';
  $('clusterMetrics').replaceChildren(
    metric('Instâncias ativas',format(c.active),format(c.stale)+' com atraso','server'),
    metric('Requisições',format(c.requests),'Desde cada inicialização','arrows'),
    metric('Latência média',c.requests?ms(c.avg_ms):'—',format(c.in_flight)+' em andamento','clock'),
    metric('Taxa de erros',errorRate,quantity(c.errors,'resposta 5xx','respostas 5xx'),'warn')
  );
  clusterTraffic(active);
  trafficShare(active,c.requests);
  renderInstances();
  $('clusterPolicy').textContent='Após '+c.stale_after+' s sem sinal, a instância sai dos totais. Após '+c.ttl+' s, sai da lista.';
}
$('instanceFilter').onchange=renderInstances;
$('instanceSearch').oninput=renderInstances;
