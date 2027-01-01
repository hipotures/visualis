// Only requests under this Pages deployment's API prefix belong to the demo.
const api = new URL('api/v1/', self.registration.scope);
self.addEventListener('install', event => event.waitUntil(self.skipWaiting()));
self.addEventListener('activate', event => event.waitUntil(self.clients.claim()));

let loading;
async function load() {
  const response = await fetch('./demo.json', {cache:'no-cache'});
  if (!response.ok) throw Error('Cannot load demo data');
  const data = await response.json();
  data.experiments = data.archives.map(({definitions, measurements}) => {
    const {experiment_id:id, version, title, description, session} = definitions[0];
    const {datasets, observed_at, status} = measurements.at(-1);
    return {id, version, title, description, session, status, count:measurements.length,
      started:Date.parse(measurements[0].observed_at), latest:Date.parse(observed_at),
      trial_identity:datasets['trial-identity'], trial_summary:datasets.summary,
      rank_reference:datasets['rank-reference']};
  });
  data.sizes = Object.fromEntries(data.archives.map(a=>[a.experiment_id,new TextEncoder().encode(JSON.stringify(a)).length]));
  return data;
}

function summary({definitions, measurements}) {
  const {experiment_id:id, title, description, version, session, datasets} = definitions[0];
  const snapshots = {}, append = {};
  const modes = new Map(datasets.map(d => [d.id,d.mode]));
  for (const {observed_at,measurement_id,datasets} of measurements) {
    for (const [name,rows] of Object.entries(datasets)) {
      const batch = {observed_at,measurement_id,rows};
      if (modes.get(name)==='snapshot') snapshots[name] = batch;
      else (append[name] ??= []).push(batch);
    }
  }
  return {id,title,description,definition_version:version,session,status:measurements.at(-1).status,
    first_observation:measurements[0].observed_at,last_observation:measurements.at(-1).observed_at,
    measurement_count:measurements.length,dataset_definitions:datasets,snapshots,append};
}

// Worker memory only. A reload gets a new client ID and the original fixtures.
const edits = new Map();
const maintenance = new Map();
const errorResponse = (status,error) => Response.json({error},{status});

async function sources(request, clientId, initial, id) {
  const {method} = request;
  if (method === 'GET' && !id) return Response.json({sources:edits.get(clientId) ?? initial});
  if (!clientId || !(id ? ['PUT','PATCH','DELETE'].includes(method) : method === 'POST')) {
    return errorResponse(405,'Unsupported source operation');
  }
  const input = method === 'DELETE' ? {} : await request.json().catch(() => null);
  if (!input || typeof input !== 'object') return errorResponse(400,'Invalid source settings');
  const clients = await self.clients.matchAll();
  for (const key of edits.keys()) {
    if (!clients.some(client => client.id === key)) edits.delete(key);
  }
  const items = edits.get(clientId) ?? structuredClone(initial);
  const source = items.find(item => item.id === id);
  if (id && !source) return errorResponse(404,'Source not found');
  if (method === 'DELETE') {
    items.splice(items.indexOf(source),1);
  } else if (method === 'PATCH') {
    if (typeof input.enabled !== 'boolean') return errorResponse(400,'Expected enabled flag');
    source.enabled = input.enabled;
  } else {
    const name = typeof input.name === 'string' ? input.name.trim() : '';
    if (!name || name.length > 128) return errorResponse(400,'Provide a name up to 128 characters');
    let url;
    try { url = new URL(input.url); } catch { return errorResponse(400,'Invalid source URL'); }
    if (!['http:','https:'].includes(url.protocol) || url.username || url.password || url.href !== url.origin+'/') {
      return errorResponse(400,'Use an HTTP or HTTPS origin without a path or credentials');
    }
    if (url.origin !== source?.url && !input.token) return errorResponse(400,'Enter a dummy token for a new URL');
    if (items.some(item => item !== source && item.url === url.origin) || (!id && items.length >= 64)) {
      return errorResponse(409,'Source already exists or limit of 64 reached');
    }
    const fields = {name,url:url.origin,last_success:null,last_error:null};
    if (source) Object.assign(source,fields);
    else items.push({id:crypto.randomUUID(),enabled:true,...fields});
  }
  edits.set(clientId,items);
  return Response.json(id ? {ok:true} : {id:items.at(-1).id});
}

async function serve(request, url, clientId) {
  const data = await (loading ??= load().catch(error => { loading = null; throw error; }));
  const path = url.pathname.slice(api.pathname.length);
  const match = /^sources(?:\/([a-zA-Z0-9_-]+))?$/.exec(path);
  if (match) return sources(request,clientId,data.sources,match[1]);
  const sizes = data.sizes;
  const total = Object.values(sizes).reduce((sum,n)=>sum+n,0);
  if (maintenance.size && ['DELETE','PATCH','POST','PUT'].includes(request.method)) {
    const clients = await self.clients.matchAll();
    for(const key of maintenance.keys())if(!clients.some(client=>client.id===key))maintenance.delete(key);
  }
  const state = maintenance.get(clientId) ?? {deleted:new Set(),archived:new Set(),bytes:total,tags:new Map(Object.entries(data.tags||{}))};
  const items = data.experiments.filter(e=>!state.deleted.has(e.id)).map(e=>({...e,archived:state.archived.has(e.id),
    tags:state.tags.get('experiments/'+e.id)??[],session_tags:state.tags.get('sessions/'+e.session.id)??[]}));
  const archives = data.archives.filter(a=>!state.deleted.has(a.experiment_id));
  const activeSizes = Object.fromEntries(items.map(e=>[e.id,sizes[e.id]]));
  if (path === 'maintenance' && request.method === 'GET') {
    return Response.json({database_bytes:state.bytes,experiment_bytes:activeSizes});
  }
  if (path === 'maintenance/vacuum' && request.method === 'POST' && clientId) {
    const before_bytes=state.bytes;
    state.bytes=Object.values(activeSizes).reduce((sum,n)=>sum+n,0);
    maintenance.set(clientId,state);
    return Response.json({before_bytes,after_bytes:state.bytes,checkpoint_complete:true});
  }
  const tagging=/^(experiments|sessions)\/([^/]+)\/tags\/([^/]+)$/.exec(path);
  if(tagging&&clientId&&['PUT','DELETE'].includes(request.method)){
    const [,kind,id,raw]=tagging,tag=decodeURIComponent(raw).trim().toLowerCase();
    if(!/^[a-z0-9_-]{1,32}$/.test(tag))return errorResponse(400,'Invalid tag');
    if(!items.some(e=>(kind==='sessions'?e.session.id:e.id)===id))return errorResponse(404,'Unknown demo resource');
    const key=kind+'/'+id,tags=new Set(state.tags.get(key));
    if(request.method==='PUT')tags.add(tag);else tags.delete(tag);
    state.tags.set(key,[...tags].sort());
    maintenance.set(clientId,state);
    return Response.json({tags:state.tags.get(key)});
  }
  const deletion=/^(experiments|sessions)\/([^/]+)$/.exec(path);
  if (deletion && ['DELETE','PATCH'].includes(request.method) && clientId) {
    const id=decodeURIComponent(deletion[2]);
    const deleted=items.filter(e=>deletion[1]==='experiments'?e.id===id:e.session?.id===id).map(e=>e.id);
    if(!deleted.length)return errorResponse(404,'Unknown demo resource');
    if(request.method==='PATCH'){
      const input=await request.json().catch(()=>null);
      if(typeof input?.archived!=='boolean')return errorResponse(400,'Expected archived flag');
      for(const id of deleted){
        if(input.archived)state.archived.add(id);
        else state.archived.delete(id);
      }
      maintenance.set(clientId,state);
      return Response.json({ids:deleted,archived:input.archived});
    }
    deleted.forEach(id=>{state.deleted.add(id);state.archived.delete(id);});
    maintenance.set(clientId,state);
    return Response.json({deleted});
  }
  if (request.method !== 'GET') return errorResponse(405,'Read-only archive');
  if (path === 'experiments') return Response.json({experiments:items});
  if (path === 'rank-catalog') return Response.json(data.catalog);
  for (const archive of archives) {
    const id = archive.experiment_id;
    if (path === 'exports/'+id) return Response.json(archive);
    if (path === 'archives/'+id) {
      // Each demo archive ends with all snapshots. The renderer trims append rows.
      return Response.json(archive);
    }
    const {id:sid,title} = archive.definitions[0].session;
    if (path === 'session-exports/'+sid) {
      const entries = archives.filter(a => a.definitions[0].session.id === sid);
      return Response.json({schema_version:1,kind:'visualis-session-summary',
        session:{id:sid,title},exported_at:new Date().toISOString(),
        coverage:{append:'all collected batches',snapshots:'latest collected batch per dataset',
          resources:'omitted',witnesses:'not included',planned_unregistered:'not included as experiments'},
        experiments:entries.map(summary)});
    }
  }
  return Response.json({error:'Unknown demo resource'}, {status:404});
}

self.addEventListener('fetch', event => {
  const url = new URL(event.request.url);
  if (url.origin === api.origin && url.pathname.startsWith(api.pathname)) {
    event.respondWith(serve(event.request,url,event.clientId).catch(error => Response.json({error:error.message},{status:503})));
  }
});
