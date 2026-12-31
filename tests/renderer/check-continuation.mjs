// Exercise data selection, stitching and deltas using the production renderer.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
const renderer=readFileSync('web/renderer/renderer.js','utf8');
const {archiveModel,readTableSort,sortedRows}=await import('data:text/javascript;base64,'+Buffer.from(renderer).toString('base64'));
const source=readFileSync('web/live/app.js','utf8');
const ctx={Date,staleAfterMs:90000,URLSearchParams,TextEncoder,sizes:new WeakMap(),readTableSort,sortedRows,maintenance:false};
for(const [start,end] of [
  ['const activitySort=','try{maintenance='],
  ['function experimentSortValue(','function renderSessionList('],
  ['function chooseExperiment(','function showObservation('],
  ['function sameArchive(','function preloadOther('],
  ['function measurementBytes(','async function refresh(']
])runInNewContext(source.slice(source.indexOf(start),source.indexOf(end)),ctx);
const session={id:'one',title:'One',group_id:'g',group_title:'Group',planned_trials:2};
const runs=Array.from({length:11},(_,i)=>({
  id:'run-'+i,title:'Identical',version:1,status:'completed',session,
  count:2,started:i*3600000,latest:i*3600000+120000,run:{budget_s:120,work_id:'objective'},
  continuation:i?{from:'run-'+(i-1),elapsed:['wall']}:null
}));
const archives=runs.map((r,i)=>({
  protocol_version:1,experiment_id:r.id,
  definitions:[{protocol_version:1,experiment_id:r.id,version:1,continuation:r.continuation,
    layout:['layout-'+i],datasets:[
      {id:'path',mode:'append',dimensions:[{id:'wall',unit:'s',type:'number',max:120},{id:'value',type:'integer'}]},
      {id:'status',mode:'snapshot',dimensions:[{id:'step',type:'integer'}]},
      ...(i===0?[{id:'old',mode:'append',dimensions:[{id:'x',type:'number'}]}]:[])
    ]}],
  measurements:[0,120].map(t=>({
    protocol_version:1,experiment_id:r.id,definition_version:1,measurement_id:'sample-'+t,
    observed_at:new Date(r.started+t*1000).toISOString(),
    datasets:{path:[{wall:t,value:i}],status:[{step:i}],...(i===0?{old:[{x:1}]}:{})}
  }))
}));
const original=JSON.stringify(archives);
const [chain,...rest]=ctx.continuationViews([...runs].reverse());
assert.equal(rest.length,0);
assert.equal(chain.parts.length,11);
assert.equal(ctx.runCountLabel(chain),'11 runs');
assert.equal(ctx.runCountLabel(runs[0]),'');
assert.equal(ctx.runCountLabel(ctx.throughRun(chain,'run-1')),'2 runs');
assert.equal(chain.count,22);
// A shorter job started and finished during the final run of an older chain.
const short={id:'short',started:chain.latest-2000,latest:chain.latest-1000,status:'completed'};
const pending={id:'pending',started:null,latest:null};
const entries=[short,chain,pending];
const archiveSort=ctx.activeListSort('experiment');
const ids=items=>Array.from(items,e=>e.id);
const recent=ctx.sortExperiments(entries);
assert.deepEqual(ids(recent),[chain.id,'short','pending']);
assert.deepEqual(ids(ctx.sortExperiments(entries,archiveSort)),ids(recent));
assert.equal(ctx.chooseExperiment(recent,entries,'short','',true,true),'short');
assert.equal(ctx.chooseExperiment(recent,[],'','',false,false),chain.id);
assert.equal(chain.started,runs[0].started);
assert.equal(chain.latest,runs.at(-1).latest);
// Manually sorting the archive must not change the selector or session order.
archiveSort.key='started';
assert.deepEqual(ids(ctx.sortExperiments(entries,archiveSort)),['short',chain.id,'pending']);
assert.deepEqual(ids(ctx.sortExperiments(entries)),ids(recent));
assert.deepEqual(ids(entries),['short',chain.id,'pending']);
assert.equal(ctx.groupSessions([chain])[0].items.length,1);
assert.equal(ctx.throughRun(chain,'run-0'),runs[0]);
// A resume starts at the preceding best, but the archive reports the full descent.
const search=runs.slice(0,2).map((run,i)=>({...run,title:'MM 4×3×3 · '+i,
  rank_progress:{start_rank:i?30:36,best_rank:i?29:30}}));
const resumed=ctx.combinedRun(search);
assert.equal(ctx.tensorName(resumed),'MM 4×3×3');
assert.equal(ctx.archiveRanks(resumed)[0].start_rank,36);
assert.equal(ctx.archiveRanks(resumed)[0].best_rank,29);
assert.equal(ctx.archiveRanks(resumed)[0].target,null);
assert.equal(ctx.archiveRanks(ctx.throughRun(resumed,'run-0'))[0].best_rank,30);
assert.equal(ctx.archiveRanks({...resumed,title:'Unrelated search'}).length,0);
const solver={rank_progress:{shape:'12×9×12',start_rank:36,best_rank:29,target:28}};
assert.equal(ctx.tensorName(solver),'12×9×12');
assert.equal(ctx.archiveRanks(solver)[0].target,28);
assert.equal(ctx.archiveRanks({...solver,trial_summary:[{policy:'static',start_rank:37,best_rank:31,target:30}]})[0].best_rank,31);
assert.equal(ctx.archiveRanks({rank_progress:{...solver.rank_progress,best_rank:37}}).length,0);
assert.equal(ctx.throughRun(chain,'run-1').count,4);
assert.equal(ctx.throughRun(chain,'missing'),undefined);
assert.equal(ctx.runProgress(chain).budget,1320);
assert.equal(ctx.runProgress(chain).elapsed,1320);
assert.equal(ctx.historySince(chain.parts,3),runs[9].started+60000);
const partial=ctx.combinedRun([runs[0],{...runs[1],status:'running',latest:runs[1].started+30000}]);
const progress=ctx.runProgress(partial,runs[1].started+30000);
assert.equal(progress.ratio,150/240);
assert.equal(progress.budget,240);
assert.equal(progress.elapsed,150);
assert.equal(ctx.runProgress(ctx.combinedRun([runs[0],{...runs[1],run:{}}])).budget,null);
const fork={...runs[2],id:'alternative'};
const heads=ctx.continuationViews([...runs,fork]);
assert.equal(heads.length,2);
assert.equal(ctx.sessionRuns({items:heads}).length,12);
assert.equal(ctx.throughRun(heads[1],'run-3'),undefined);
assert.throws(()=>ctx.continuationViews([runs[0],{...runs[1],session:{...session,id:'different'}}]));
assert.equal(ctx.continuationViews([runs[0],{...runs[1],continuation:null}]).length,2);

const requests=[];
ctx.request=async path=>{
  requests.push(path);
  const i=Number(path.split('?')[0].split('-')[1]);
  const data=structuredClone(archives[i]);
  if(path.includes('after_seq'))data.measurements=data.measurements.slice(2);
  return {json:async()=>data,headers:{get:()=>String(archives[i].measurements.length)}};
};
const signal=new AbortController().signal;
const full=await ctx.loadArchive(chain,0,null,signal);
const model=archiveModel(full.archive);
assert.equal(model.definition.layout[0],'layout-10');
assert.equal(model.rows.get('path').length,22);
assert.equal(model.rows.get('path').at(-1).wall,1320);
assert.equal(model.rows.get('path')[3].wall,240);
assert.equal(model.rows.get('status')[0].step,10);
assert.equal(model.rows.has('old'),false);
assert.equal(requests.length,11);
const earlier=await ctx.loadArchive(ctx.throughRun(chain,'run-2'),0,null,signal);
const historical=archiveModel(earlier.archive);
assert.equal(historical.rows.get('path').length,6);
assert.equal(historical.rows.get('path').at(-1).wall,360);
assert.equal(historical.definition.layout[0],'layout-2');
assert.equal(JSON.stringify(archives),original);
const before=requests.length;
archives[10].measurements.push({...archives[10].measurements[0],measurement_id:'extra',
  observed_at:new Date(runs.at(-1).started+1000).toISOString(),datasets:{path:[{wall:1,value:8}]}});
const updated=ctx.combinedRun([...runs.slice(0,-1),{...runs.at(-1),count:3}]);
const next=await ctx.loadArchive(updated,0,full,signal);
assert.equal(requests.length,before+1);
assert.match(requests.at(-1),/run-10\?.*after_seq=2/);
assert.equal(archiveModel(next.archive).rows.get('path')[21].wall,1201);
console.log('PASS: 10 continuations, 1 dashboard, pinned layouts, additive budgets, forks, delta refresh');
