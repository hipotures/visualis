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

async function serve(request, url) {
  if (request.method !== 'GET') return Response.json({error:'Read-only demo'}, {status:405});
  const data = await (loading ??= load().catch(error => { loading = null; throw error; }));
  const path = url.pathname.slice(api.pathname.length);
  if (path === 'sources') return Response.json({sources:data.sources});
  if (path === 'experiments') return Response.json({experiments:data.experiments});
  if (path === 'rank-catalog') return Response.json(data.catalog);
  for (const archive of data.archives) {
    const id = archive.experiment_id;
    if (path === 'exports/'+id) return Response.json(archive);
    if (path === 'archives/'+id) {
      // Each demo archive ends with all snapshots. The renderer trims append rows.
      return Response.json(archive);
    }
    const {id:sid,title} = archive.definitions[0].session;
    if (path === 'session-exports/'+sid) {
      const entries = data.archives.filter(a => a.definitions[0].session.id === sid);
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
    event.respondWith(serve(event.request,url).catch(error => Response.json({error:error.message},{status:503})));
  }
});
