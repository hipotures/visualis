import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const read = file => readFileSync('_site/'+file,'utf8');
assert.equal(read('live/app.js'), readFileSync('web/live/app.js','utf8'));
assert.match(read('index.html'), /src=".\/register.js"/);
assert.doesNotMatch(read('index.html'), /src=".\/live\/app.js"/);
assert.match(read('web/gallery/index.html'), /url=\.\.\/\.\.\//);
const scope = 'https://example.org/visualis/';
const handlers = {};
const self = {registration:{scope},addEventListener(name,fn){handlers[name]=fn;}};
runInNewContext(read('service-worker.js'), {
  self,URL,Response,
  async fetch(path) {
    assert.equal(path,'./demo.json');
    return new Response(read('demo.json'));
  }
});
function request(path,method='GET') {
  let response;
  handlers.fetch({request:{url:new URL(path,scope).href,method},respondWith(value){response=value;}});
  return response;
}
async function get(path) {
  const response = await request('api/v1/'+path);
  assert.equal(response.status,200,path);
  return response.json();
}
assert.equal(request('/api/v1/sources'),undefined);
assert.equal(request('https://other.example/visualis/api/v1/sources'),undefined);
assert.equal(request('live/app.js'),undefined);
for(const method of ['POST','PUT','PATCH','DELETE']){
  assert.equal((await request('api/v1/sources',method)).status,405);
}
assert.equal((await request('api/v1/unknown')).status,404);
const {sources} = await get('sources');
assert.equal(sources.length,3);
for(const source of sources) {
  assert.match(source.url,/^http:\/\/192\.168\.50\.1[123]:8790$/);
  assert(!('token' in source));
}
const {experiments} = await get('experiments');
assert.equal(new Set(experiments.map(x=>x.id)).size,15);
assert.equal(experiments.length,15);
assert.equal(experiments[0].trial_summary[0].best_rank,33);
assert.equal((await get('rank-catalog')).records.sw4.zt,33);
const sessions = new Set(experiments.map(x=>x.session.id));
assert.equal(sessions.size,3);
for(const id of sessions){
  const summary = await get('session-exports/'+id);
  assert.equal(summary.experiments.length,experiments.find(e=>e.session.id===id).session.planned_trials);
  assert(summary.experiments.every(e=>e.session.id===id && e.append.progress.length && e.snapshots.summary));
}
for(const item of experiments){
  const archive = await get('archives/'+item.id+'?latest_snapshots=true&since_ms='+item.started);
  assert.deepEqual(archive,await get('exports/'+item.id));
  assert.equal(archive.experiment_id,item.id);
  assert.equal(item.status,'completed');
  const progress = archive.measurements.flatMap(m=>m.datasets.progress??[]);
  const result = item.trial_summary[0];
  assert.equal(progress[0].rank,result.start_rank);
  assert.equal(progress.at(-1).rank,result.best_rank);
  assert(archive.definitions[0].widgets.filter(w=>w.kind==='chart').length>=2);
}
console.log('PASS: shared frontend, API scope, read-only replay, sources, sessions and 15 archives');
