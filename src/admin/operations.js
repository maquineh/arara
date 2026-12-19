// Conteúdo recebido do servidor sempre passa por textContent.
function clearOperations() {
  $('retryDialog').close();
  $('retryRow').hidden=true;
  $('sagaFilter').value='all';
  for(const id of ['opMetrics','routeCount','gateways','grpcState','grpcServices','deliveryState','delivery','brokerName','broker','sagaList']) {
    $(id).replaceChildren();
  }
}
function grid(headers, rows) {
  const table=node('table'), head=node('thead'), body=node('tbody'), labels=node('tr');
  for (const title of headers) labels.append(node('th','',title));
  head.append(labels);
  for (const values of rows) {
    const tr=node('tr');
    for(const value of values) {
      const cell=node('td');
      cell.append(value);
      tr.append(cell);
    }
    body.append(tr);
  }
  table.append(head,body);
  return table;
}
function counts(entries) {
  const group=node('div','opCounts');
  for(const [key,value] of entries) {
    const item=node('div');
    item.append(node('small','',key),node('b','',format(value)));
    group.append(item);
  }
  return group;
}
const sagaStates = {
  running:['Em execução',''], completed:['Concluída',''],
  pending:['Pendente','warn'], failed:['Falha','bad'],
  compensating:['Em compensação','warn'], compensated:['Compensada','blue']
};
function sagaList() {
  const store=data?.integrations.sagas, target=$('sagaList');
  $('sagaFilter').disabled=!store?.recent?.length;
  if(!store || store.unavailable) {
    target.replaceChildren(empty(store ? 'Não foi possível consultar o diário de sagas.' : 'O diário de sagas está desativado.'));
    return;
  }
  const filter=$('sagaFilter').value;
  const items=store.recent.filter(item=>filter==='all'||item.status===filter);
  const records=items.map(item=>{
    const status=sagaStates[item.status] || ['Desconhecido','off'];
    const progress=node('div','step');
    const meter=node('progress',item.status);
    meter.max=item.steps_total||1;
    meter.value=item.steps_done;
    meter.setAttribute('aria-label','Etapas de '+item.workflow);
    progress.append(meter,item.steps_done+' de '+item.steps_total);
    return [node('code','',item.workflow),badge(...status),progress,
      new Date(item.updated_at*1000).toLocaleString('pt-BR',{dateStyle:'short',timeStyle:'medium'})];
  });
  target.replaceChildren(!records.length ? empty('Nenhuma execução recente para este filtro.') :
    grid(['Fluxo','Estado','Etapas aplicadas','Última atualização'],records));
}
function quantity(value, singular, plural) {
  return format(value)+' '+(value===1?singular:plural);
}
function operations() {
  const {gateway, grpc, durable, outbox, sagas} = data.integrations;
  const routes=gateway||[];
  const sum=key=>routes.reduce((v,r)=>v+r[key],0);
  const available=outbox && !outbox.unavailable;
  const known=sagas && !sagas.unavailable;
  const total=known ? Object.keys(sagaStates).reduce((n,key)=>n+sagas[key],0) : 0;
  const waiting=available?outbox.pending+outbox.delivering+outbox.retrying:0;
  $('opMetrics').replaceChildren(
    metric('Gateway',gateway?format(sum('requests')):'—',gateway?quantity(sum('denied'),'acesso negado','acessos negados'):'Sem rotas','arrows'),
    metric('Chamadas gRPC',grpc?format(grpc.requests):'—',grpc?format(grpc.errors)+' com erro':'Desativado','layers'),
    metric('A entregar',available?format(waiting):'—',available?quantity(outbox.dead,'falha definitiva','falhas definitivas'):'Outbox sem dados','box'),
    metric('Sagas',known?format(total):'—',known?quantity(sagas.pending+sagas.failed,'exige atenção','exigem atenção'):'Sem diário ativo','flow')
  );
  $('routeCount').textContent=routes.length?(routes.length===1?'1 rota':routes.length+' rotas'):'';
  $('gateways').replaceChildren(routes.length ?
    grid(['Prefixo e destino','Acesso','Chamadas','5xx'],routes.map(g=>{
      const name=node('div','routeName');
      name.append(node('code','',g.prefix),node('small','',g.service));
      return [name,g.protected?badge('Keycloak','blue'):badge('Público','off'),format(g.requests),format(g.errors)];
    })) : empty('Nenhuma rota configurada no gateway.'));
  $('grpcState').replaceChildren(grpc ? (grpc.serving?badge('Ativo'):badge('Indisponível','bad')) : badge('Desativado','off'));
  $('grpcServices').replaceChildren(...(grpc ?
    grpc.services.map(s=>row('server',s,s==='grpc.health.v1.Health'?'Verificação de saúde':'Chamadas autenticadas',node('code','protocol','HTTP/2'))) :
    [empty('Nenhum servidor gRPC nesta instância.')]));
  $('delivery').replaceChildren();
  $('retryRow').hidden=!(data.replay && available && outbox.dead>0);
  if (available) {
    const done=outbox.published;
    const total=done+outbox.dead+waiting;
    const rate=total ? format(done/total*100)+'%' : '—';
    $('deliveryState').replaceChildren(outbox.dead ? badge('Revisar falhas','bad') :
      waiting ? badge('Em processamento','warn') : badge('Em dia'));
    const line=node('div','deliveryLine');
    line.append(node('b','',rate),node('span','',format(done)+' de '+quantity(total,'evento publicado','eventos publicados')));
    const meter=node('progress','publication');
    meter.setAttribute('aria-label','Eventos publicados');
    meter.max=total||1;
    meter.value=done;
    $('delivery').append(line,meter,counts([['Pendentes',outbox.pending],['Em envio',outbox.delivering],['Retentativas',outbox.retrying],['Falhas',outbox.dead]]));
  } else {
    $('deliveryState').replaceChildren(outbox ? badge('Indisponível','bad'):badge('Desativada','off'));
    $('delivery').append(empty(outbox?'Não foi possível consultar o banco.':'A publicação transacional não está configurada.'));
  }
  const name=durable?.backend==='kafka'?'Kafka':'RabbitMQ';
  $('brokerName').replaceChildren(durable?badge(name,'blue'):badge('Desativados','off'));
  if (durable) {
    const details=node('div','brokerInfo');
    details.append(icon('waves'),node('strong','',durable.closed?'Produtor encerrado':'Confirmações locais'),
      node('small','',quantity(durable.published,'publicação','publicações')));
    $('broker').replaceChildren(details,counts([['Consumo',durable.consumed],['Retentativas',durable.retried],['Rejeições',durable.rejected],['Falhas',durable.failures]]));
  } else $('broker').replaceChildren(empty('Nenhum produtor persistente configurado.'));
  sagaList();
}
$('sagaFilter').onchange=sagaList;
$('retryDead').onclick=()=>{ if(data?.replay && !busy) $('retryDialog').showModal(); };
$('cancelRetry').onclick=()=>$('retryDialog').close();
$('confirmRetry').onclick=()=>{
  $('retryDialog').close();
  if(data?.replay && !busy) load('/outbox/retry');
};
