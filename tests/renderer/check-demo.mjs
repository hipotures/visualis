import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';

const read = file => readFileSync('_site/'+file,'utf8');
assert.equal(read('live/app.js'), readFileSync('web/live/app.js','utf8'));
assert.equal(read('live/lists.js'), readFileSync('web/live/lists.js','utf8'));
assert.match(read('index.html'), /src=".\/register.js"/);
assert.doesNotMatch(read('index.html'), /src=".\/live\/app.js"/);
assert.match(read('web/gallery/index.html'), /url=\.\.\/\.\.\//);
const scope = 'https://example.org/visualis/';
const handlers = {};
const self = {clients:{matchAll:async()=>[{id:'tab'},{id:'other'}]},registration:{scope},addEventListener(name,fn){handlers[name]=fn;}};
runInNewContext(read('service-worker.js'), {
  self,URL,Response,structuredClone,crypto,TextEncoder,
  async fetch(path) {
    assert.equal(path,'./demo.json');
    return new Response(read('demo.json'));
  }
});
function request(path,method='GET',body,clientId='tab') {
  let response;
  handlers.fetch({clientId,request:new Request(new URL(path,scope),{method,body:JSON.stringify(body)}),respondWith(value){response=value;}});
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
  assert.equal((await request('api/v1/experiments',method)).status,405);
}
assert.equal((await request('api/v1/unknown')).status,404);
const {sources} = await get('sources');
assert.equal(sources.length,3);
for(const source of sources) {
  assert.match(source.url,/^http:\/\/192\.168\.50\.1[123]:8790$/);
  assert(!('token' in source));
}
const input = {name:'Test',url:'http://192.168.50.14:8790',token:'x'.repeat(32)};
const write = (method,id,body) => request('api/v1/sources'+(id?'/'+id:''),method,body);
assert.equal((await write('POST','',{...input,token:null})).status,400);
assert.equal((await write('POST','',{...input,url:'https://user:pass@example.org'})).status,400);
const {id} = await (await write('POST','',input)).json();
assert.ok(id);
assert.equal((await write('POST','',input)).status,409);
assert.equal((await write('PUT',id,{name:'Edited',url:input.url})).status,200);
assert.equal((await write('PUT',id,{name:'Edited',url:'https://example.org'})).status,400);
assert.equal((await write('PATCH',id,{enabled:false})).status,200);
const edited = (await get('sources')).sources;
assert.equal(edited.length,4);
assert.equal(edited.at(-1).name,'Edited');
assert.equal(edited.at(-1).enabled,false);
assert(!JSON.stringify(edited).includes(input.token));
const other = await request('api/v1/sources','GET',undefined,'other');
assert.deepEqual((await other.json()).sources,sources);
assert.equal((await write('PATCH',id,{enabled:true})).status,200);
assert.equal((await get('sources')).sources.at(-1).enabled,true);
assert.equal((await write('DELETE',id)).status,200);
assert.deepEqual((await get('sources')).sources,sources);
assert.equal((await write('PATCH',id,{enabled:false})).status,404);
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
console.log('PASS: shared frontend, API scope, source edits and isolation, sources, sessions and 15 archives');

const initialSize = (await get('maintenance')).database_bytes;
const session = experiments[0].session.id;
const tagsPath='api/v1/sessions/'+session+'/tags/';
const editTag=async(path,method='PUT')=>(await request(path,method)).json();
assert.deepEqual((await editTag(tagsPath+'TEST')).tags,['ramp','sw4','test']);
assert.deepEqual((await editTag(tagsPath+'test')).tags,['ramp','sw4','test']);
assert.deepEqual((await editTag('api/v1/experiments/sw4-nopool/tags/quick')).tags,['baseline','quick']);
assert.equal((await request(tagsPath+'two%20words','PUT')).status,400);
assert.equal((await request('api/v1/experiments/missing/tags/test','PUT')).status,404);
assert.equal((await get('experiments')).experiments.filter(e=>e.session_tags.includes('test')).length,4);
assert.deepEqual((await (await request('api/v1/experiments','GET',undefined,'other')).json()).experiments,experiments);
assert.deepEqual((await get('exports/sw4-nopool')),JSON.parse(read('demo.json')).archives.find(a=>a.experiment_id==='sw4-nopool'));
assert.deepEqual((await editTag(tagsPath+'test','DELETE')).tags,['ramp','sw4']);
const archived = await request('api/v1/sessions/'+session,'PATCH',{archived:true});
assert.equal(archived.status,200);
assert((await get('experiments')).experiments.filter(e=>e.session.id===session).every(e=>e.archived));
assert.equal((await get('experiments')).experiments.length,15);
assert.equal((await (await request('api/v1/experiments','GET',undefined,'other')).json()).experiments.some(e=>e.archived),false);
const removed = await request('api/v1/sessions/'+session,'DELETE');
assert.equal(removed.status,200);
const {deleted} = await removed.json();
assert.equal(deleted.length,experiments.filter(e=>e.session.id===session).length);
assert.equal((await get('experiments')).experiments.length,15-deleted.length);
assert.equal((await request('api/v1/archives/'+deleted[0])).status,404);
assert.equal((await request(tagsPath+'test','PUT')).status,404);
const vacuum = await (await request('api/v1/maintenance/vacuum','POST',{})).json();
assert.equal(vacuum.before_bytes,initialSize);
assert(vacuum.after_bytes<initialSize);
assert.equal((await (await request('api/v1/experiments','GET',undefined,'other')).json()).experiments.length,15);
