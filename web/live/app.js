import {renderArchive,clearArchive,resetChartZoom,formatTime,sortedRows,readTableSort,bindSortHeaders} from '../renderer/renderer.js';
import {confirmDialog,validateInline,toast,setFieldError} from '../vendor/the-mechanics/the-mechanics.js';
import {createList,setupPanelZoom} from './lists.js';

const $ = id => document.getElementById(id);
const form = $('source-form'), select = $('experiments'), dashboard = $('dashboard');
const sizes = new WeakMap();
const archiveCache = new Map();
let prefetch;
let pinnedRun = '', selectedView, followPreference = true;
let view, refreshRequest, currentPage, experimentItems = [], sourceItems = [], selectedId = '', pendingSelection = '', previewArchivedId = '', sourceSignature = '', loaded = false;
const number = new Intl.NumberFormat();
const statuses = {running:'Running',completed:'Completed',failed:'Failed',interrupted:'Interrupted'};
const pages = ['dashboard','sessions','experiments','sources'];
let selectedSession='', catalogSnapshot=null;
let maintenance=false, maintenanceStats=null, maintenanceBusy=false;
const listPages={experiment:{page:1,size:20},session:{page:1,size:10}};
const activitySort={key:'latest',direction:'descending'};
const listSort={experiment:readTableSort('experiments',activitySort),session:readTableSort('sessions')};
try{maintenance=localStorage.getItem('visualis-maintenance')==='true';}catch{}
const matrixSort=new Map();
const mib=bytes=>Number.isFinite(bytes)?number.format(Math.round(bytes/1048576*100)/100)+' MiB':'—';

try {
  selectedSession=localStorage.getItem('visualis-selected-session')||'';
  selectedId=localStorage.getItem('visualis-selected-experiment')||'';
  const saved=JSON.parse(localStorage.getItem('visualis-rank-catalog'));
  if(saved?.records&&Number.isFinite(Date.parse(saved.fetched_utc)))catalogSnapshot=saved;
} catch {}
const uiRevision = document.querySelector('meta[name="visualis-ui-revision"]')?.content;
const restoreKey = 'visualis-restore-workspace';
let reloading = false;
const staleAfterMs = 90000;
const followKey = 'visualis-follow-new-experiments', rangeKey='visualis-dashboard-range';
function following(){return $('follow-new').getAttribute('aria-pressed')==='true';}
function setFollowing(on){
  followPreference=on;
  const button=$('follow-new');
  button.setAttribute('aria-pressed',String(!pinnedRun&&on));
  button.title=pinnedRun?'Viewing a permanent link. Follow new experiments':on?'Follow new experiments: on':'Follow new experiments: off';
}
try {
  setFollowing(localStorage.getItem(followKey)!=='false');
  const range=localStorage.getItem(rangeKey);
  if([...$('range').options].some(o=>o.value===range))$('range').value=range;
} catch {}
try {
  const saved = JSON.parse(sessionStorage.getItem(restoreKey));
  sessionStorage.removeItem(restoreKey);
  if (typeof saved?.id === 'string') selectedId = saved.id;
  if ([...$('range').options].some(option => option.value === saved?.range)) $('range').value = saved.range;
} catch {}

function message(text, error = false) {
  $('message').textContent = text;
  $('message').toggleAttribute('data-error',error);
}
function report(error) {
  if (error.name === 'AbortError') return;
  if (currentPage === 'dashboard') toast({title:error.message,timeout:6000});
  else message(error.message,true);
}
// Only new IDs trigger auto-follow. An update can move an existing experiment
// to the top of the selector without changing the open dashboard.
function chooseExperiment(items, oldItems, previous, explicit, follow, initialized) {
  if (explicit && items.some(item => item.id === explicit)) return explicit;
  items=items.filter(item=>!item.archived);
  const has = id => items.some(item => item.id === id);
  if (follow && initialized) {
    const known = new Set(oldItems.map(item => item.id));
    const next = items.find(item => !known.has(item.id) && (item.status === 'running' || item.status == null));
    if (next) return next.id;
  }
  if (has(previous)) return previous;
  const successor=items.find(item=>item.parts?.some(p=>p.id===previous));
  if(successor)return successor.id;
  return (items.find(item => item.status === 'running') || items[0])?.id || '';
}
// Collapse a linear history to its tip. Forks keep one entry per distinct tip.
// The server enforces the full session, work and schema invariants on import.
function continuationViews(items) {
  const byId=new Map(items.map(item=>[item.id,item]));
  const parents=new Set(items.map(item=>item.continuation?.from));
  return items.filter(item=>!parents.has(item.id)).map(item=>{
    const parts=[item], seen=new Set([item.id]);
    while(item.continuation){
      const prev=byId.get(item.continuation.from);
      if(!prev||seen.has(prev.id)||!prev.session||prev.session.id!==item.session?.id||
         prev.session.group_id!==item.session.group_id||prev.run?.work_id!==item.run?.work_id)
        throw Error('Invalid continuation for '+item.id);
      seen.add(prev.id);
      parts.push(prev);
      item=prev;
    }
    return combinedRun(parts.reverse());
  });
}
function combinedRun(parts){
  if(parts.length===1)return parts[0];
  return {...parts.at(-1),parts,started:parts[0].started,
    count:parts.reduce((sum,p)=>sum+p.count,0)};
}
function throughRun(head,id){
  if(!id||head?.id===id)return head;
  const index=head?.parts?.findIndex(p=>p.id===id)??-1;
  return index<0?undefined:combinedRun(head.parts.slice(0,index+1));
}
function sessionRuns(session){
  return [...new Map(session.items.flatMap(e=>e.parts||[e]).map(e=>[e.id,e])).values()];
}
function runCountLabel(item){
  return item.parts?.length>1?item.parts.length+' runs':'';
}
function observedMs(part){
  return Number.isFinite(part.latest)&&Number.isFinite(part.started)?Math.max(0,part.latest-part.started):0;
}
// Convert a window of active time to the original UTC boundary.
function historySince(parts,span){
  if(!span)return null;
  let left=span*60000;
  for(let i=parts.length-1;i>=0;i--){
    const part=parts[i], duration=observedMs(part);
    if(duration>=left)return part.latest-left;
    left-=duration;
  }
  return parts[0].started;
}
// The selected run supplies the layout. Never rewrite producer archives or UTC.
function stitchArchive(parts,windows){
  const last=windows.at(-1).archive, def=last.definitions.at(-1);
  const fields=new Set(def.continuation.elapsed||[]);
  const visible=new Set(def.datasets.map(d=>d.id));
  let offset=0;
  const measurements=[];
  for(let i=0;i<parts.length;i++){
    const part=parts[i], source=windows[i].archive;
    if(source.experiment_id!==part.id)throw Error('Continuation archive mismatch');
    let finalClock;
    for(const m of source.measurements){
      const datasets=Object.create(null);
      for(const [id,rows] of Object.entries(m.datasets)){
        if(!visible.has(id))continue;
        datasets[id]=!fields.size?rows:rows.map(row=>{
          let result=row;
          for(const name of fields)if(Number.isFinite(row[name])){
            finalClock=Math.max(finalClock??0,row[name]);
            if(offset){
              if(result===row)result={...row};
              result[name]+=offset;
            }
          }
          return result;
        });
      }
      measurements.push({...m,datasets,experiment_id:last.experiment_id,definition_version:def.version,
        measurement_id:String(i).padStart(10,'0')+'-'+m.measurement_id});
    }
    offset+=finalClock??observedMs(part)/1000;
  }
  // Time bounds and quantization describe local clocks. Cumulative coordinates
  // may include fractional offsets even for an integer stopwatch.
  const datasets=def.datasets.map(d=>({...d,dimensions:d.dimensions.map(dim=>{
    if(!fields.has(dim.id))return dim;
    const {max,quantization,origin,...clock}=dim;
    return {...clock,type:'number'};
  })}));
  return {...last,definitions:[{...def,datasets}],measurements};
}
function ageText(ms) {
  if (ms == null) return '—';
  const s = Math.max(0,Math.floor(ms/1000));
  const h = Math.floor(s/3600), m = Math.floor(s%3600/60);
  return h ? h+'h '+m+'m '+s%60+'s' : m ? m+'m '+s%60+'s' : s+'s';
}
// Legacy trial-aware producers emit roughly every 30 s without declaring run.cadence_s.
function isTrialTelemetry(experiment){
  return Boolean(
    experiment?.trial_identity?.length||
    experiment?.trial_summary?.length||
    experiment?.plan_progress?.length||
    experiment?.budget_state?.length||
    String(experiment?.id||'').startsWith('ats-')
  );
}
function expectedCadenceMs(experiment){
  const declared=experiment?.run?.cadence_s;
  if(Number.isFinite(declared)&&declared>0)return declared*1000;
  return isTrialTelemetry(experiment)?30000:null;
}
function freshnessThresholds(experiment){
  const cadence=expectedCadenceMs(experiment);
  if(cadence==null)return null;
  // Preserve 60s/120s for 30s producers while leaving headroom for default 10s polling on fast cadences.
  return {delayed:Math.max(cadence*2,cadence+15000),stale:Math.max(cadence*4,cadence+45000)};
}
function freshness(experiment,now=Date.now()){
  const latest=experiment?.latest;
  if(!Number.isFinite(latest))return {state:'pending',label:'Waiting for data',age:null};
  const age=Math.max(0,now-latest);
  if(experiment.status!=='running')return {state:'none',label:'Last sample',age};
  const limits=freshnessThresholds(experiment);
  if(!limits)return {state:'none',label:'Last sample',age};
  if(age>limits.stale)return {state:'error',label:'Data stale',age};
  if(age>limits.delayed)return {state:'warning',label:'Data delayed',age};
  return {state:'complete',label:'Data fresh',age};
}
// The producer assigns disjoint slot ranges before search. Merge ranges
// defensively to prevent retries or duplicate archives inflating completion.
function planRow(item){
  const r=item?.plan_progress?.[0];
  if(!r||typeof r.plan_id!=='string'||!r.plan_id||
      ![r.total,r.offset,r.slots,r.completed].every(Number.isSafeInteger)||
      r.total<1||r.total>1000000||r.offset<0||r.slots<1||r.completed<0||
      r.completed>r.slots||r.offset+r.slots>r.total)return null;
  return r;
}
function plannedProgress(items,onlyId=null){
  const plans=new Map();let legacy=0;
  for(const item of items){
    const row=planRow(item);
    if(!row){legacy++;continue;}
    if(onlyId!==null&&row.plan_id!==onlyId)continue;
    if(!plans.has(row.plan_id))plans.set(row.plan_id,{total:row.total,ranges:[],invalid:false});
    const p=plans.get(row.plan_id);
    if(p.total!==row.total)p.invalid=true;
    if(row.completed>0)p.ranges.push([row.offset,row.offset+row.completed]);
  }
  let total=0,completed=0;
  for(const p of plans.values()){
    if(p.invalid)return null;
    total+=p.total;
    let end=0;
    for(const [a,b] of p.ranges.sort((a,b)=>a[0]-b[0]||a[1]-b[1])){
      completed+=Math.max(0,b-Math.max(a,end));end=Math.max(end,b);
    }
  }
  return total?{completed,total,legacy,plans:plans.size}:null;
}
function sessionProgress(items){
  const declared=new Set(items.map(item=>item.session?.planned_trials)
    .filter(n=>Number.isSafeInteger(n)&&n>=1&&n<=1000000));
  const tally=plannedProgress(items);
  const completed=items.filter(item=>item.status==='completed').length;
  if(declared.size===1){
    const unplannedCompleted=items.filter(item=>!planRow(item)&&item.status==='completed').length;
    return {completed:tally?tally.completed+unplannedCompleted:completed,total:[...declared][0],declared:true};
  }
  return tally??{completed,total:items.length,observed:true};
}
function budgetControl(experiment){
  const rows=experiment?.budget_state;
  if(!Array.isArray(rows)||!rows.length)return null;
  const policy=experiment.trial_summary?.at(-1)?.policy;
  const row=rows.find(r=>r.policy===policy)??(rows.length===1?rows[0]:null);
  if(!row||!['fixed','plateau','adaptive'].includes(row.mode)||
     !Number.isFinite(row.minimum_s)||row.minimum_s<=0||
     !Number.isFinite(row.elapsed_s)||row.elapsed_s<0||
     !Number.isFinite(row.stagnation_s)||row.stagnation_s<0)return null;
  return row;
}
// A stale running report is not evidence that the process is still alive.
function hasRecentReport(experiment,now=Date.now()){
  if(experiment?.status!=='running'||!Number.isFinite(experiment.latest))return false;
  const limit=freshnessThresholds(experiment)?.stale??staleAfterMs;
  return now-experiment.latest<=limit;
}
function runProgress(experiment,now=Date.now()){
  if(experiment?.parts){
    const progress=experiment.parts.map(p=>runProgress(p,now));
    const last=progress.at(-1);
    const elapsed=progress.reduce((sum,p)=>sum+(p?.reported??p?.elapsed??0),0);
    const budgets=experiment.parts.map((p,i)=>progress[i]?.budget??p.run?.budget_s);
    const budget=budgets.every(n=>n>0)?budgets.reduce((a,b)=>a+b,0):null;
    return {elapsed,budget,reported:elapsed,reportedWall:false,running:last?.running,live:last?.live,
      ratio:budget==null?null:Math.min(1,elapsed/budget)};
  }
  if(!experiment||!Number.isFinite(experiment.started)||!Number.isFinite(experiment.latest))return null;
  const running=experiment.status==='running';
  const live=hasRecentReport(experiment,now);
  const elapsed=Math.max(0,(live?now:experiment.latest)-experiment.started)/1000;
  const identity=experiment.trial_identity?.[0];
  const single=experiment.trial_identity?.length===1&&typeof identity?.policies==='string'&&identity.policies.split(',').filter(p=>p.trim()).length===1;
  const declaredBudget=Number.isFinite(experiment.run?.budget_s)&&experiment.run.budget_s>0?experiment.run.budget_s:null;
  const budget=declaredBudget??(single&&Number.isFinite(identity.budget_s)&&identity.budget_s>0?identity.budget_s:null);
  // Prefer measured trial wall time when available; otherwise use elapsed time for explicit run.budget_s.
  const row=single?rankRows(experiment).find(r=>r.policy===identity.policies.trim()):null;
  const reportedWall=Number.isFinite(row?.wall_s)&&row.wall_s>=0?row.wall_s:null;
  const reported=reportedWall??(declaredBudget!=null?elapsed:null);
  const control=budgetControl(experiment);
  if(control&&control.mode!=='fixed'){
    const extending=control.elapsed_s>=control.minimum_s;
    const stagnation=Number.isFinite(control.stagnation_limit_s)&&control.stagnation_limit_s>0?control.stagnation_limit_s:null;
    return {elapsed:live?elapsed:control.elapsed_s,budget:control.minimum_s,reported:control.elapsed_s,reportedWall:true,running,live,control,extending,
      ratio:extending?(stagnation!=null?Math.min(1,control.stagnation_s/stagnation):null):Math.min(1,control.elapsed_s/control.minimum_s)};
  }
  return {elapsed,budget,reported,reportedWall:reportedWall!=null,running,live,ratio:budget!=null&&reported!=null?Math.min(1,reported/budget):null};
}
function statusInfo(experiment, now = Date.now()) {
  if (!experiment || experiment.latest == null) return ['Waiting for first measurement','pending'];
  if (experiment.status === 'running') {
    const f=freshness(experiment,now);
    if(f.state==='error')return ['Running · data stale','danger'];
    if(f.state==='warning')return ['Running · data delayed','pending'];
    return !freshnessThresholds(experiment)&&now-experiment.latest>staleAfterMs
      ? ['Running · no recent data','pending'] : ['Running','success'];
  }
  if (experiment.status === 'completed') return ['Completed','success'];
  if (experiment.status === 'failed') return ['Failed','danger'];
  if (experiment.status === 'interrupted') return ['Interrupted','pending'];
  return ['Unknown status','pending'];
}
// Keep historical titles intact in metadata; shorten only their selector presentation.
function tensorName(item) {
  const values=[...new Set((Array.isArray(item.trial_identity)?item.trial_identity:[]).map(r=>r.tensor).filter(s=>typeof s==='string'&&s.trim()))];
  if(values.length)return values.join(', ');
  const progress=item.rank_progress;
  if(typeof progress?.shape==='string'&&/^\d+×\d+×\d+$/.test(progress.shape))return progress.shape;
  // Older named benchmark definitions encode the format in the case ID.
  // Never infer a tensor from rank alone or from a generic custom case.
  if(typeof item.title!=='string')return '';
  if(progress&&!('shape' in progress))return item.title.match(/^MM \d+×\d+×\d+(?= · |$)/)?.[0]||'';
  const known=item.title.match(/^ATS ([a-z]{2}\d+)(?:[- ]|$)/);
  return known?.[1]||'';
}
function shortTitle(title) {
  const legacy = title.match(/^ATS (\S+) \S+ \S+ reward dwell=\S+ cap=\d+ joint=(\S+) migration=\d+ repeat (\d+)$/);
  if (legacy) {
    const [,name,mode,repeat] = legacy;
    const policy = mode === 'learned' ? 'Paired Ridge' : mode === 'random' ? 'Random Joint' : 'joint off';
    return name+' · '+policy+' · #'+(Number(repeat)+1);
  }
  const chars = Array.from(title);
  return chars.length > 58 ? chars.slice(0,55).join('')+'…' : title;
}
function selectorStatus(experiment, now = Date.now()) {
  const [label,tone] = statusInfo(experiment,now);
  if (experiment.status === 'completed' && experiment.latest != null) return {label,tone:'completed',symbol:'✓'};
  return {label,tone,symbol:tone==='success'?'●':experiment.status==='failed'?'×':'!'};
}
function updateOption(option, experiment, now = Date.now()) {
  const {label,tone,symbol} = selectorStatus(experiment,now);
  option.textContent = symbol+' '+[shortTitle(experiment.title),runCountLabel(experiment)].filter(Boolean).join(' · ');
  option.dataset.tone = tone;
  option.title = label+' · '+experiment.title;
  option.setAttribute('aria-label',label+' · '+experiment.title);
}
function groupSessions(items) {
  const sessions=new Map();
  for(const item of items){
    const s=item.session;if(!s?.id||!s.group_id)continue;
    if(!sessions.has(s.id))sessions.set(s.id,{id:s.id,title:s.title,tags:item.session_tags||[],groups:new Map(),items:[]});
    const session=sessions.get(s.id);
    if(!session.groups.has(s.group_id))session.groups.set(s.group_id,{title:s.group_title,items:[]});
    session.groups.get(s.group_id).items.push(item);session.items.push(item);
  }
  return [...sessions.values()];
}
function experimentStatus(item){
  if(item.archived)return 'Archived';
  if(item.latest==null)return 'Waiting';
  return statuses[item.status]||'Unknown';
}
function experimentFields(item){
  return (item.parts||[item]).flatMap(run=>{
    const s=run.session;
    const policies=(run.trial_identity||[]).flatMap(identity=>
      String(identity.policies||'').split(',').map(p=>algorithmName(p.trim(),identity)));
    return [run.id,run.title,run.description,tensorName(run),run.run?.work_id,
      s?.id,s?.title,s?.group_id,s?.group_title,...policies,...rankRows(run).map(r=>r.policy)];
  });
}
function sessionFields(session){
  return [session.title,session.id,...session.items.flatMap(experimentFields)];
}
function rankRows(item) {
  if(!Array.isArray(item.trial_summary))return [];
  return item.trial_summary.filter(r=>typeof r.policy==='string'&&Number.isSafeInteger(r.start_rank)&&Number.isSafeInteger(r.best_rank)&&Number.isSafeInteger(r.target)&&r.best_rank>0&&r.best_rank<=r.start_rank);
}
// An append-only upper bound may have no decision target. Keep this archive
// fallback separate from trial summaries used for budgets and catalog records.
function archiveRanks(item){
  if(item.trial_summary?.length||item.trial_identity?.length)return rankRows(item);
  const last=item.rank_progress,first=item.parts?.[0]??item;
  if(!last||!tensorName(item)||tensorName(first)!==tensorName(item))return [];
  const start=first.rank_progress?.start_rank,best=last.best_rank;
  if(!Number.isSafeInteger(start)||!Number.isSafeInteger(best)||best<1||best>start)return [];
  const target=Number.isSafeInteger(last.target)&&last.target>=0?last.target:null;
  return [{start_rank:start,best_rank:best,target}];
}
// A reduction from the input is not a catalog record. Compare only with
// the historical, pinned ZT reference, never a later refreshed catalog.
function rankComparison(row,reference){
  if(!row)return {label:'No observation',tone:'neutral',compact:'—'};
  const zt=reference?.catalog_zt;
  if(!Number.isSafeInteger(zt)||zt<=0)return {label:'ZT reference unknown',tone:'neutral',compact:'—'};
  const delta=row.best_rank-zt;
  return delta<0?{label:Math.abs(delta)+' below pinned ZT',tone:'record',compact:'−'+Math.abs(delta)}:
    delta===0?{label:'Pinned ZT matched',tone:'matched',compact:'='}:
    {label:delta+' above pinned ZT',tone:'neutral',compact:'+'+delta};
}
// The current producer reports a historical ZT reference explicitly.
 // Do not infer the coefficient ring from an overall catalog record.
function referenceDelta(row,reference){
  const comparison=rankComparison(row,reference);
  return {...comparison,text:comparison.compact==='—'?'—':(comparison.compact==='='?'0':comparison.compact)+' ZT'};
}
function rankOverview(item){
  if(!item||(!item.trial_identity?.length&&!rankRows(item).length))return null;
  const identities=item.trial_identity||[], identity=identities[0], rows=rankRows(item);
  if(new Set(identities.map(x=>x.tensor)).size>1)return null;
  const starts=new Set(rows.map(r=>r.start_rank)),targets=new Set(rows.map(r=>r.target));
  if(starts.size>1||targets.size>1)return null;
  const positive=v=>Number.isSafeInteger(v)&&v>0?v:null;
  const best=rows.reduce((a,b)=>a==null||b.best_rank<a.best_rank?b:a,null);
  const ref=item.rank_reference?.[0];
  return {start:positive(best?.start_rank??identity?.start_rank),best:positive(best?.best_rank),
    zt:positive(ref?.catalog_zt),overall:positive(ref?.catalog_overall),
    target:positive(best?.target??identity?.target_rank),comparison:referenceDelta(best,ref),
    policy:best?algorithmName(best.policy,identity):null};
}
function algorithmName(policy,identity){
  return policy==='frontier-ml'&&identity?.joint_mode==='learned'?'Paired Ridge':
    policy==='frontier-ml'&&identity?.joint_mode==='random'?'Random Joint':policy;
}
function comparisonRows(items) {
  const columns=new Map(),algorithms=new Map(),other=[];
  for(const item of items){
    const identity=item.trial_identity?.[0],ref=item.rank_reference?.[0];
    if(!identity?.tensor){other.push(item);continue;}
    const tensor=identity.tensor;
    if(!columns.has(tensor))columns.set(tensor,[]);
    columns.get(tensor).push({item,identity,ref});
    const expected=String(identity.policies||'').split(',').map(p=>p.trim()).filter(Boolean);
    const rows=rankRows(item);
    for(const policy of new Set([...expected,...rows.map(r=>r.policy)])){
      const name=algorithmName(policy,identity);
      if(!algorithms.has(name))algorithms.set(name,new Map());
      const cells=algorithms.get(name);
      if(!cells.has(tensor))cells.set(tensor,[]);
      cells.get(tensor).push({item,identity,ref,row:rows.find(r=>r.policy===policy)});
    }
  }
  return {columns,algorithms,other};
}
function headerIdentity(item){
  if(!item)return null;
  const rows=Array.isArray(item.trial_identity)?item.trial_identity:[];
  const identity=rows.length===1?rows[0]:null;
  const tensor=tensorName(item);
  const policies=typeof identity?.policies==='string'?identity.policies.split(',').map(p=>p.trim()).filter(Boolean):[];
  const policy=policies.map(p=>algorithmName(p,identity)).join(' / ');
  const title=tensor&&policy?tensor+' · '+policy:shortTitle(item.title);
  const settings=[];
  if(identity){
    const budget=item.parts?runProgress(item).budget:identity.budget_s;
    if(Number.isFinite(budget)&&budget>0)settings.push(['Budget',budget+' s']);
    if(Number.isSafeInteger(identity.walkers)&&identity.walkers>0)settings.push(['Walkers',String(identity.walkers)]);
    if(typeof identity.seed==='string')settings.push(['Seed',identity.seed]);
    if(typeof identity.walker_state==='string')settings.push(['State',identity.walker_state]);
    if(Number.isSafeInteger(identity.repeat)&&identity.repeat>=0)settings.push(['Repeat','#'+(identity.repeat+1)]);
  }
  return {title,session:item.session?.title||'',group:item.session?.group_title||'',settings};
}
function renderHeaderIdentity(experiment){
  const header=$('dashboard-identity'), info=headerIdentity(experiment);
  header.hidden=!info;
  if(!info)return;
  $('dashboard-heading').textContent=info.title;
  const context=$('dashboard-session-context');
  context.textContent=[info.session,info.group].filter(Boolean).join(' / ');
  context.hidden=!context.textContent;
  const settings=$('dashboard-settings-summary');
  const signature=JSON.stringify(info.settings);
  if(settings.dataset.signature!==signature){
    settings.replaceChildren(...info.settings.map(([label,value])=>{
      const field=el('div','','visualis-header-field');
      field.append(el('span',label,'tm-meta'),el('strong',value));return field;
    }));
    settings.dataset.signature=signature;
  }
  settings.hidden=!info.settings.length;
}
function renderRankOverview(experiment){
  const summary=rankOverview(experiment),bar=$('dashboard-rank-overview');
  bar.hidden=!summary;
  if(!summary)return;
  for(const key of ['start','best','zt','overall','target']){
    $('rank-'+key).textContent=summary[key]??'—';
  }
  $('rank-best').dataset.tone=summary.comparison.tone;
  $('rank-comparison').textContent=summary.comparison.text;
  $('rank-comparison').dataset.tone=summary.comparison.tone;
  $('rank-comparison').title=summary.comparison.label;
  $('rank-best').title=summary.policy?'Best verified rank reported by '+summary.policy:'No verified rank reported yet';
}
function showObservation(experiment, loading = false) {
  renderHeaderIdentity(experiment);
  renderRankOverview(experiment);
  const state=$('dashboard-state'), now=Date.now();
  state.hidden=!experiment;
  if(experiment){
    const status=selectorStatus(experiment,now);
    select.dataset.tone=status.tone;
    const fresh=freshness(experiment,now);
    const mark=$('dashboard-freshness-mark'), indicator=$('dashboard-freshness');
    const stale=experiment.status==='running'&&Number.isFinite(experiment.latest)&&!hasRecentReport(experiment,now);
    mark.dataset.state=stale&&fresh.state==='none'?'warning':fresh.state;
    const terminal=experiment.status==='completed'||experiment.status==='failed'||experiment.status==='interrupted';
    // Terminal runs do not accrue freshness alarms.
    indicator.hidden=terminal;
    $('dashboard-age').hidden=stale;
    $('dashboard-age').textContent=fresh.age==null?'—':ageText(fresh.age);
    const description=(stale?'No recent data; last sample':fresh.label)+(fresh.age==null?'':': '+ageText(fresh.age)+' ago');
    indicator.title=description;
    indicator.setAttribute('aria-label',description);
    $('dashboard-freshness-label').textContent=stale?'No recent data':fresh.state==='warning'?'Delayed':fresh.age==null?'Waiting':'Data';
    const terminalStatus=$('dashboard-terminal');
    terminalStatus.hidden=!terminal&&!experiment.archived;
    terminalStatus.textContent=experiment.archived?'Archived · '+status.label:(terminal?status.label:'');
    terminalStatus.dataset.tone=experiment.archived?'pending':status.tone;
    const progress=runProgress(experiment,now), meter=$('dashboard-progress');
    const control=progress?.control,extending=progress?.extending===true;
    meter.hidden=progress?.ratio==null;
    if(progress?.ratio!=null){
      meter.value=progress.ratio;
      meter.title=extending
        ?'Reported stagnation '+ageText(control.stagnation_s*1000)+' / '+ageText(control.stagnation_limit_s*1000)
        :(progress.reportedWall?'Reported trial wall time ':'Elapsed time ')+ageText(progress.reported*1000)+' / '+ageText(progress.budget*1000);
      meter.setAttribute('aria-label',meter.title);
    }
    meter.dataset.mode=extending?'stagnation':'minimum';
    $('dashboard-duration').textContent=progress?ageText(progress.elapsed*1000):'—';
    $('dashboard-duration').title=experiment.parts?'Active time across '+experiment.parts.length+' runs, excluding pauses between them':
      stale?'Recorded duration through last observation; process status unconfirmed':'Elapsed since first observation, not GPU kernel time';
    $('dashboard-budget').textContent=progress?.budget!=null?(control?(extending?' +':' / min '+ageText(progress.budget*1000)):' / '+ageText(progress.budget*1000)):'';
    const note=$('dashboard-budget-note');
    note.hidden=!control;
    if(control){
      const reason=String(control.reason||'');
      const probability=Number.isFinite(control.probability)?Math.round(control.probability*100)+'%':null;
      const label=terminal?({'model-stop':'ML stop','max-time':'Max time','stagnation':'Stagnation'}[reason]||reason)
        :extending?('Plateau '+ageText(control.stagnation_s*1000)+' / '+ageText(control.stagnation_limit_s*1000)+(probability!=null?' · ML '+probability:''))
        :control.mode==='adaptive'?'Adaptive':'Plateau';
      note.textContent=label;
      note.title='Budget: '+control.mode+'; decision: '+reason+'; model '+(control.model_active?'validated':'inactive / plateau fallback')+
        (probability!=null?'; next-window gain probability '+probability:'')+
        (Number.isSafeInteger(control.rank_at_minimum)?'; rank at minimum '+control.rank_at_minimum:'');
    }
    const plan=planRow(experiment);
    const sessionTally=experiment.session?.id?sessionProgress(experimentItems.filter(e=>e.session?.id===experiment.session.id)):null;
    const tally=sessionTally?.declared?sessionTally:(plan?plannedProgress(experimentItems,plan.plan_id):null);
    const planDisplay=$('dashboard-plan');
    planDisplay.hidden=!tally;
    if(tally){
      planDisplay.textContent=tally.completed+'/'+tally.total;
      planDisplay.title=tally.completed+' of '+tally.total+' trials completed'+(tally.declared?' in session':(plan.completed<plan.slots?'; current slot '+(plan.offset+plan.completed+1):''));
      planDisplay.setAttribute('aria-label',planDisplay.title);
    }
    $('dashboard-samples').textContent=number.format(experiment.count)+' samples';
    $('dashboard-samples').title='First: '+(experiment.started==null?'—':formatTime(experiment.started,undefined,false,true))+'; last: '+(experiment.latest==null?'—':formatTime(experiment.latest,undefined,false,true));
  } else delete select.dataset.tone;
  $('dashboard-load').textContent=loading?'Loading charts…':'';
  const detail = $('dashboard-description');
  const fullTitle = experiment?.title || '';
  const desc = experiment?.description || '';
  $('dashboard-full-title').textContent = shortTitle(fullTitle) !== fullTitle ? fullTitle : '';
  $('dashboard-description-text').textContent = desc;
  detail.hidden = !experiment || (!desc && shortTitle(fullTitle) === fullTitle);
}
function renderLive(archive) {
  // UTC can include pauses between runs. Keep the requested active duration separate.
  renderArchive(dashboard,archive.archive,{sinceMs:archive.since,startedMs:archive.started,latestMs:archive.latest,
    elapsedWindowS:archive.span*60,sharedTime:true,showOverview:false});
}
function showPage() {
  const [page,run] = location.hash.slice(1).split('/');
  const next = pages.includes(page) ? page : 'dashboard';
  const pin = page==='dashboard'&&run&&/^[a-zA-Z0-9_-]{1,80}$/.test(run)?run:'';
  if (currentPage === next && pinnedRun===pin) return;
  if($('panel-zoom').open)$('panel-zoom').close();
  if($('tag-editor').open)$('tag-editor').close();
  pinnedRun=pin;
  setFollowing(followPreference);
  currentPage = next;
  for (const name of pages) $('page-' + name).hidden = name !== next;
  for (const link of document.querySelectorAll('[data-view]')) {
    if (link.dataset.view === next) link.setAttribute('aria-current','page');
    else link.removeAttribute('aria-current');
  }
  document.title = next[0].toUpperCase() + next.slice(1) + ' — Visualis';
  if (next === 'dashboard') { if (!pendingSelection) previewArchivedId = ''; resetView(); refresh(true,loaded); }
  if (next === 'sessions') renderSessions();
  if (next === 'experiments') renderExperiments();
  requestAnimationFrame(fitVisiblePage);
}
function openExperiment(id) {
  location.hash='dashboard/'+id;
}
function showHistory(head,selected){
  const menu=$('run-history'), link=$('run-link');
  menu.hidden=!head?.parts;
  link.hidden=!selected;
  if(!selected)return;
  if(head.id!==selected.id&&select.selectedIndex>=0)updateOption(select.options[select.selectedIndex],selected);
  link.href='#dashboard/'+selected.id;
  link.title='Dashboard through '+selected.id;
  if(menu.hidden)return;
  const signature=head.parts.map(p=>p.id).join('/');
  if(menu.dataset.signature!==signature){
    menu.dataset.signature=signature;
    menu.replaceChildren(...head.parts.map((p,i)=>{
      const option=new Option('History '+(i+1)+'/'+head.parts.length+' · '+p.id.slice(0,8),p.id);
      option.title=p.title+' · '+p.id;
      return option;
    }).reverse());
  }
  menu.value=selected.id;
  menu.title='Showing data through '+selected.id;
}
function updateOverview() {
  $('nav-sessions').textContent = number.format(groupSessions(experimentItems).length);
  $('nav-experiments').textContent = number.format(experimentItems.length);
  $('nav-sources').textContent = number.format(sourceItems.length);
  const previewing=Boolean(previewArchivedId&&experimentItems.some(e=>e.id===previewArchivedId));
  const hasVisible=experimentItems.some(e=>!e.archived)||previewing;
  $('dashboard-empty').hidden = hasVisible;
  $('dashboard-data').hidden = !hasVisible;
  $('dashboard-empty-title').textContent = sourceItems.length ? 'Waiting for experiment data' : 'Connect your first source';
  $('dashboard-empty-note').textContent = sourceItems.length ? 'Measurements will appear after a source publishes its first experiment definition and the collector synchronizes.' : 'Register a source on a compute host to collect experiment definitions and measurements automatically.';
  $('empty-source').textContent = sourceItems.length ? 'View sources' : 'Connect a source';
  if(!hasVisible&&experimentItems.length){
    $('dashboard-empty-title').textContent='All experiments are archived';
    $('dashboard-empty-note').textContent='Unarchive an experiment from Experiments to display its dashboard.';
    $('empty-source').textContent='View experiments';
  }
}
async function loadMaintenance(){
  if(!maintenance)return;
  const data=await (await request('maintenance')).json();
  maintenanceStats=data;
  $('maintenance-size').textContent='Database: '+mib(data.database_bytes)+' (last refresh)';
  renderExperiments();
  if(currentPage==='sessions')renderSessions();
}
function trashAction(kind,item){
  const button=iconAction('Delete '+kind,async()=>{
    if(maintenanceBusy||!maintenance)return;
    const count=kind==='session'?sessionRuns(item).length:1;
    if(!await confirmDialog({title:'Delete '+item.title+'?',body:'Permanently remove '+count+' experiment(s), their measurements and dashboard definitions. Deleted experiment IDs will no longer be collected.',confirm:'Delete',danger:true}))return;
    if(maintenanceBusy||!maintenance)return;
    maintenanceBusy=true;
    try{
      const data=await (await request(kind+'s/'+encodeURIComponent(item.id),'DELETE')).json();
      for(const [key,value] of archiveCache)if(data.deleted.includes(value.id))archiveCache.delete(key);
      prefetch?.controller.abort();prefetch=null;
      resetView();
      await refresh();
      await loadMaintenance();
      toast({title:'Deleted '+data.deleted.length+' experiment(s)'});
    }finally{maintenanceBusy=false;}
  },'M2 4h12M6 4V2h4v2M4 4l.7 10h6.6L12 4M6.5 6v6M9.5 6v6');
  return button;
}
function archiveToggle(kind,item){
  const archived=kind==='session'?item.items.every(e=>e.archived):Boolean(item.archived);
  const label=(archived?'Unarchive ':'Archive ')+kind;
  const button=iconAction(label,async()=>{
    await request(kind+'s/'+encodeURIComponent(item.id),'PATCH',{archived:!archived});
    await refresh();
  },'M2 2h12v4H2zM3 6v8h10V6M6 9h4');
  button.setAttribute('aria-pressed',String(archived));
  return button;
}
function sessionStatus(session){
  const archived=session.items.filter(e=>e.archived).length;
  if(archived===session.items.length)return 'Archived';
  if(archived)return 'Partially archived';
  if(session.items.some(e=>e.status==='running'))return 'Active';
  if(session.items.every(e=>e.status==='completed'))return 'Completed';
  return 'Idle';
}
function sessionBytes(session){
  const sizes=sessionRuns(session).map(item=>maintenanceStats?.experiment_bytes[item.id]);
  return sizes.every(Number.isFinite)?sizes.reduce((sum,n)=>sum+n,0):null;
}
function sessionStart(session){
  const starts=session.items.map(item=>item.started).filter(Number.isFinite);
  return starts.length?Math.min(...starts):null;
}
function sessionDateCell(session){
  const started=sessionStart(session);
  if(started===null)return el('td','—','visualis-timestamp');
  const date=new Intl.DateTimeFormat('en-GB',{
    day:'2-digit',month:'short',year:'2-digit',timeZone:document.documentElement.dataset.visualisTimeZone||'UTC'
  }).format(started);
  const cell=el('td',date,'visualis-timestamp');
  cell.title=formatTime(started,undefined,false,true);
  return cell;
}
function sessionSortValue(session,key){
  switch(key){
    case 'session':return session.title;
    case 'status':return sessionStatus(session);
    case 'started':return sessionStart(session);
    case 'experiments':return session.items.length;
    case 'count':return sessionRuns(session).reduce((sum,item)=>sum+item.count,0);
    case 'bytes':return sessionBytes(session);
  }
}
function experimentSortValue(e,key){
  if(key==='latest'||key==='started')return e[key];
  const row=archiveRanks(e)[0],ref=e.rank_reference?.[0]?.catalog_zt;
  switch(key){
    case 'title':return e.title;
    case 'session':return e.session?.title;
    case 'tensor':return tensorName(e)||null;
    case 'status':return e.archived?'Archived':statusInfo(e)[0];
    case 'result':return row?.best_rank;
    case 'target':return row?.target;
    case 'delta':return row&&Number.isSafeInteger(ref)&&ref>0?row.best_rank-ref:null;
    case 'bytes':return maintenanceStats?.experiment_bytes[e.id];
    default:return e[key];
  }
}
function sortExperiments(items,sort=activitySort){
  return sortedRows(items,sort,experimentSortValue);
}
function activeListSort(kind){
  const sort=listSort[kind];
  if(!maintenance&&(sort.key==='bytes'||kind==='session'&&sort.key==='count'))
    return kind==='session'?{key:null,direction:'ascending'}:activitySort;
  return sort;
}
function renderSessionList(sessions,total){
  $('session-measurements-heading').hidden=!maintenance;
  $('session-bytes-heading').hidden=!maintenance;
  const {page,size}=listPages.session;
  const start=(page-1)*size;
  const rows=sessions.slice(start,start+size).map(session=>{
    const row=el('tr',''),name=el('td','','tm-cell-primary');
    row.dataset.id=session.id;
    row.setAttribute('aria-selected',String(session.id===selectedSession));
    const button=el('button',session.title,'tm-link');
    button.type='button';
    const choose=()=>{
      selectedSession=session.id;
      try{localStorage.setItem('visualis-selected-session',selectedSession);}catch{}
      renderSessions();
      if($('panel-zoom').open)zoom.show('session-detail-panel');
      else if(matchMedia('(max-width:1199px)').matches)$('session-detail-panel').scrollIntoView({block:'start'});
    };
    button.onclick=choose;
    row.onclick=event=>{if(!event.target.closest('button'))choose();};
    name.append(button);
    const state=sessionStatus(session);
    const status=el('td','');
    status.append(el('span',state,'tm-badge tm-badge--'+(['Active','Completed'].includes(state)?'success':'pending')));
    const controls=el('td','','visualis-experiment-actions');
    controls.append(archiveToggle('session',session));
    row.append(name,status,sessionDateCell(session),el('td',number.format(session.items.length),'tm-num'),lists.session.tagCell(session));
    if(maintenance){
      const bytes=sessionBytes(session);
      row.append(el('td',number.format(sessionRuns(session).reduce((sum,item)=>sum+item.count,0)),'tm-num'),el('td',mib(bytes),'tm-num'));
      controls.append(trashAction('session',session));
    }
    row.append(controls);return row;
  });
  lists.session.show(rows,sessions.length,total);
  renderPagination('session',sessions.length,renderSessions);
}
function renderSessions(){
  const all=groupSessions(experimentItems);
  const sessions=sortedRows(lists.session.filter(all,sessionStatus,sessionFields),activeListSort('session'),sessionSortValue);
  const pagination=listPages.session;
  pagination.page=Math.min(pagination.page,Math.max(1,Math.ceil(sessions.length/pagination.size)));
  const selectedIndex=sessions.findIndex(s=>s.id===selectedSession);
  if(selectedIndex<0){if(loaded||sessions.length)selectedSession=sessions[(pagination.page-1)*pagination.size]?.id||'';}
  else pagination.page=Math.floor(selectedIndex/pagination.size)+1;
  if(selectedSession&&loaded){try{localStorage.setItem('visualis-selected-session',selectedSession);}catch{}}
  $('session-export').disabled=!selectedSession;
  $('session-empty').hidden=!!sessions.length;
  $('session-empty').textContent=all.length?'No matching sessions.':'No sessions yet.';
  $('session-detail-panel').hidden=!selectedSession;
  renderSessionList(sessions,all.length);
  if(!selectedSession&&$('panel-zoom').contains($('session-detail-panel')))zoom.show('session-panel');
  const root=$('session-detail');root.replaceChildren();
  const session=sessions.find(s=>s.id===selectedSession);if(!session)return;
  $('session-detail-title').textContent=session.title;
  const active=session.items.filter(e=>e.status==='running').length;
  const tally=sessionProgress(session.items);
  const overview=el('div','','visualis-plan-line');
  if(!tally.observed){
    const count=el('strong',tally.completed+'/'+tally.total,'visualis-plan-count');
    count.title=tally.declared?'Completed / planned trials in session':'Completed / planned trials across registered plans';
    overview.append(count);
    if(tally.legacy)overview.append(el('span',tally.legacy+' unplanned','tm-meta'));
  }else overview.append(el('span',tally.completed+'/'+tally.total+' observed','tm-meta'));
  overview.append(el('span',active+' active','tm-meta'));
  const archived=session.items.filter(e=>e.archived).length;
  if(archived)overview.append(el('span',archived===session.items.length?'Archived':archived+' archived','tm-badge tm-badge--pending'));
  root.append(overview);
  for(const [groupId,group] of session.groups){
    const section=el('section','','visualis-session-block');
    const heading=el('div','','visualis-plan-line visualis-plan-heading');
    heading.append(el('h3',group.title));
    const progress=plannedProgress(group.items);
    if(tally.declared){
      // The session total does not specify how many slots belong to each group.
      const groupCompleted=progress?progress.completed+group.items.filter(item=>!planRow(item)&&item.status==='completed').length:
        group.items.filter(item=>item.status==='completed').length;
      const count=el('strong',session.groups.size===1?groupCompleted+'/'+tally.total:groupCompleted+' completed','visualis-plan-count');
      count.title='Completed trials in this group';
      heading.append(count);
    }else if(progress){
      const count=el('strong',progress.completed+'/'+progress.total,'visualis-plan-count');
      count.title='Completed / planned trials';
      heading.append(count);
      if(progress.legacy)heading.append(el('span',progress.legacy+' unplanned','tm-meta'));
    }
    section.append(heading);
    const {columns,algorithms,other}=comparisonRows(group.items);
    const tensors=[...columns.keys()].sort((a,b)=>a.localeCompare(b,undefined,{numeric:true}));
    if(tensors.length){
      const wrap=el('div','','visualis-session-matrix tm-table-wrap'),table=el('table','','tm-table'),head=table.createTHead().insertRow(),body=table.createTBody();
      const matrixKey='matrix:'+JSON.stringify([session.id,groupId]);
      if(!matrixSort.has(matrixKey))matrixSort.set(matrixKey,readTableSort(matrixKey));
      const order=matrixSort.get(matrixKey),headers=[];
      const algorithmHeader=el('th','Algorithm / reference');
      head.append(algorithmHeader);headers.push([algorithmHeader,'algorithm']);
      for(const tensor of tensors){
        const th=el('th',tensor,'tm-col-num');
        th.title='Sort algorithms by best verified rank';
        head.append(th);headers.push([th,tensor]);
      }
      bindSortHeaders(headers,order,matrixKey,renderSessions);
      const references=[
        ['Naive',tensor=>columns.get(tensor).map(x=>x.ref?.naive_rank).find(Number.isSafeInteger)??catalogSnapshot?.records[tensor]?.naive],
        ['ZT at start',tensor=>{
          const values=[...new Set(columns.get(tensor).map(x=>x.ref?.catalog_zt).filter(Number.isSafeInteger))];
          return values.length>1?'mixed: '+values.join(', '):values[0];
        }],
        ['Live ZT',tensor=>catalogSnapshot?.records[tensor]?.zt],
        ['Live overall',tensor=>{const c=catalogSnapshot?.records[tensor];return c?.overall==null?null:c.overall+(c.ring?' '+c.ring:'');}]
      ];
      for(const [label,get] of references){
        const tr=body.insertRow();tr.append(el('th',label));
        for(const tensor of tensors)tr.append(el('td',get(tensor)??'—','tm-num'));
      }
      const sorted=sortedRows(algorithms.entries(),order,([name,cells],key)=>{
        if(key==='algorithm')return name;
        const ranks=(cells.get(key)||[]).flatMap(entry=>entry.row?[entry.row.best_rank]:[]);
        return ranks.length?Math.min(...ranks):null;
      });
      for(const [name,cells] of sorted){
        const tr=body.insertRow();tr.append(el('th',name));
        for(const tensor of tensors){
          const td=el('td','','tm-num');const entries=cells.get(tensor)||[];
          if(!entries.length)td.textContent='—';
          for(const {item,identity,ref,row} of entries){
            const result=row?row.start_rank+' → '+row.best_rank:'—';
            const comparison=rankComparison(row,ref);
            const button=el('button',result,'tm-link'+(comparison.tone==='record'?' visualis-rank-gain':''));
            button.type='button';button.onclick=()=>openExperiment(item.id);
            const runStatus=selectorStatus(item);
            const repeat=Number.isSafeInteger(identity.repeat)?identity.repeat+1:null;
            const detail=(repeat===null?'':'Repeat '+repeat+'; ')+comparison.label+'; '+runStatus.label;
            button.title=detail;
            button.setAttribute('aria-label',tensor+' '+name+': '+result+'; '+detail);
            const meta=el('div','','visualis-cell-meta');
            const status=el('span',runStatus.symbol+(repeat===null?'':' #'+repeat),'visualis-cell-status');
            status.dataset.tone=runStatus.tone;
            status.title=runStatus.label;
            const delta=el('span',comparison.compact,'visualis-cell-delta');
            delta.dataset.tone=comparison.tone;
            delta.title=comparison.label;
            meta.append(status);
            if(item.parts)meta.append(el('span',runCountLabel(item),'tm-meta'));
            meta.append(delta);
            td.append(button,meta);
          }
          tr.append(td);
        }
      }
      wrap.append(table);section.append(wrap);
      section.append(el('p','ΔZT: + above reference, = matched, − below reference; — unknown.','tm-meta visualis-matrix-legend'));
    }
    for(const item of other){
      const line=el('div','','visualis-session-controls');
      const label=el('span',selectorStatus(item).symbol+' '+item.title);
      if(item.parts)label.append(el('span',' · '+runCountLabel(item),'tm-meta'));
      line.append(label,action('Open dashboard',()=>openExperiment(item.id)));section.append(line);
    }
    root.append(section);
  }
}
function timestampCell(value){
  const cell=el('td',value==null?'—':formatTime(value),'visualis-timestamp');
  if(value!=null)cell.title=formatTime(value,undefined,false,true);
  return cell;
}
function iconAction(label,fn,pathData){
  const button=action(label,fn);
  button.classList.add('tm-btn--icon');
  button.textContent='';
  button.setAttribute('aria-label',label);
  button.title=label;
  const ns='http://www.w3.org/2000/svg';
  const svg=document.createElementNS(ns,'svg');
  for(const [key,value] of Object.entries({viewBox:'0 0 16 16',class:'tm-icon','aria-hidden':'true',focusable:'false'}))svg.setAttribute(key,value);
  const path=document.createElementNS(ns,'path');
  path.setAttribute('d',pathData);
  svg.append(path);button.append(svg);
  return button;
}
function dashboardAction(id){return iconAction('Open dashboard',()=>openExperiment(id),'M2 14V9M6 14V4M10 14V7M14 14V2M1 14.5h14');}
function archiveAction(id){return iconAction('Download this run only',()=>downloadArchive(id),'M8 2v8.5M4.5 7L8 10.5 11.5 7M2.5 13.5h11');}
function renderExperiments() {
  $('maintenance-bytes-heading').hidden=!maintenance;
  const items=sortExperiments(lists.experiment.filter(experimentItems,experimentStatus,experimentFields),activeListSort('experiment'));
  const filtered=experimentItems.length>0;
  $('experiment-empty').hidden = !!items.length;
  $('experiment-empty-title').textContent = filtered ? 'No matching experiments' : 'No experiments yet';
  $('experiment-empty-note').textContent = filtered ? 'Try a different search or clear the filters.' : 'Collected definitions and measurements will appear here.';
  $('experiment-empty-sources').hidden=filtered;
  const pagination=listPages.experiment;
  pagination.page=Math.min(pagination.page,Math.max(1,Math.ceil(items.length/pagination.size)));
  const start=(pagination.page-1)*pagination.size;
  renderPagination('experiment',items.length,renderExperiments);
  const rows=items.slice(start,start+pagination.size).map(e => {
    const row = document.createElement('tr');
    row.dataset.id=e.id;
    row.onclick=event=>{if(!event.target.closest('button,a')&&!window.getSelection()?.toString())openExperiment(e.id);};
    const title = el('td','','visualis-archive-label tm-cell-primary');
    const link=el('a',shortTitle(e.title),'tm-link');
    link.href='#dashboard/'+e.id;
    const id=el('span',e.id,'visualis-experiment-id');
    id.title=e.id;
    title.append(link,id);
    // Detailed descriptions remain on the dashboard and searchable in the archive.
    title.title=[e.title,e.description].filter(Boolean).join('\n');
    const count = el('td',number.format(e.count),'tm-num');
    if(e.parts)count.append(el('div',runCountLabel(e),'tm-meta'));
    const status = el('td','');
    const [label,tone] = statusInfo(e);
    const badge=el('span',e.archived?'Archived':label,'tm-badge tm-badge--'+(e.archived?'pending':tone));
    if(e.archived)badge.title=label;
    status.append(badge);
    const started=timestampCell(e.started);
    const latest=timestampCell(e.latest);
    const version = el('td','v' + e.version);
    const controls = document.createElement('td');
    controls.className='visualis-experiment-actions';
    const dashboardButton=dashboardAction(e.id);
    controls.append(dashboardButton,archiveAction(e.id),archiveToggle('experiment',e));
    const session=el('td','','visualis-archive-label');
    session.append(el('span',e.session?.title||'—'));
    if(e.session){
      session.append(el('span',e.session.group_title,'visualis-experiment-description'));
      session.title=[e.session.title,e.session.group_title].join('\n');
    }
    const result=el('td','','tm-num visualis-archive-metric');
    const target=el('td','','tm-num visualis-archive-metric');
    const delta=el('td','','tm-num visualis-archive-metric');
    const ranks=archiveRanks(e);
    for(const r of ranks){
      const algorithm=algorithmName(r.policy,e.trial_identity?.[0]);
      const comparison=referenceDelta(r,e.rank_reference?.[0]);
      const line=el('span',(ranks.length>1?algorithm+': ':'')+r.start_rank+' → '+r.best_rank,'visualis-archive-rank');
      const goal=el('span',r.target==null?'—':String(r.target));
      const change=el('span',comparison.text);
      line.dataset.tone=change.dataset.tone=comparison.tone;
      line.title=algorithm?algorithm+' · verified result':'Verified upper bound';
      goal.title=r.target==null?'No target reported':algorithm?algorithm+' · target':'Reported target';
      change.title=algorithm+' · '+comparison.label;
      result.append(line);target.append(goal);delta.append(change);
    }
    if(!ranks.length){result.textContent='—';target.textContent='—';delta.textContent='—';}
    const tensor=el('td',tensorName(e)||'—','visualis-tensor-name');
    row.append(title,session,status,lists.experiment.tagCell(e),tensor,result,target,delta,count,started,latest,version);
    if(maintenance){
      row.append(el('td',mib(maintenanceStats?.experiment_bytes[e.id]),'tm-num'));
      controls.append(trashAction('experiment',e));
    }
    row.append(controls);
    return row;
  });
  lists.experiment.show(rows,items.length,experimentItems.length);
}
function renderPagination(kind,total,render){
  const target=$(kind+'-pagination');
  target.hidden=!total;
  const pagination=listPages[kind],{page,size}=pagination;
  const last=Math.max(1,Math.ceil(total/size));
  const signature=JSON.stringify([page,size,total]);
  if(target.dataset.signature===signature)return;
  target.dataset.signature=signature;
  const button=(label,value,description)=>{
    const control=el('button',label,'tm-pagination__page');
    control.type='button';
    control.setAttribute('aria-label',description);
    control.disabled=value<1||value>last;
    if(value===page&&typeof label==='number')control.setAttribute('aria-current','page');
    control.onclick=()=>{
      pagination.page=value;
      if(kind==='session')selectedSession='';
      render();
    };
    return control;
  };
  const first=Math.max(1,Math.min(page-2,last-4)),end=Math.min(last,first+4);
  target.replaceChildren(el('span',((page-1)*size+1)+'–'+Math.min(page*size,total)+' of '+total,'tm-pagination__info'),
    button('‹',page-1,'Previous page'),
    ...Array.from({length:Math.max(0,end-first+1)},(_,i)=>button(first+i,first+i,'Page '+(first+i))),
    button('›',page+1,'Next page'));
}
// Keep the first visible record on resize. Measure actual rows rather than
// assuming a fixed pixel height across themes, zoom levels and window sizes.
function fitVisiblePage(){
  const kind=currentPage==='sessions'?'session':currentPage==='experiments'?'experiment':null;
  if(!kind)return;
  const wrap=$(kind+'-table-wrap'),footer=$(kind+'-pagination'),body=$(kind+'-list');
  if(wrap.hidden||!body.rows.length)return;
  const header=wrap.querySelector('thead');
  const rowHeight=Math.max(...Array.from(body.rows,row=>row.getBoundingClientRect().height));
  const dialog=$('panel-zoom');
  if(dialog.open&&!dialog.contains(wrap))return;
  const top=dialog.open?dialog.getBoundingClientRect().top:0;
  const height=dialog.open?window.innerHeight*.92:window.innerHeight;
  const available=height-Math.max(0,wrap.getBoundingClientRect().top+header.offsetHeight-top)-footer.getBoundingClientRect().height-24-(wrap.offsetHeight-wrap.clientHeight);
  if(!rowHeight)return;
  const size=Math.max(1,Math.min(100,Math.floor(available/rowHeight)));
  const pagination=listPages[kind];
  if(size===pagination.size)return;
  pagination.page=Math.floor((pagination.page-1)*pagination.size/size)+1;
  pagination.size=size;
  if(kind==='session')renderSessions();else renderExperiments();
}
function el(tag, text, cls = '') {
  const node = document.createElement(tag);
  node.className = cls;
  node.textContent = text;
  return node;
}
async function request(path, method = 'GET', body, signal) {
  const response = await fetch('./api/v1/' + path, {
    method, signal, redirect:'error', cache:'no-store',
    headers:body ? {'Content-Type':'application/json'} : {},
    body:JSON.stringify(body)
  });
  signal?.throwIfAborted();
  if (!response.ok) {
    const data = await response.json().catch(() => ({}));
    throw Error(data.error || 'HTTP ' + response.status);
  }
  const revision = response.headers.get('x-visualis-ui-revision');
  if (method === 'GET' && path === 'experiments' && uiRevision && revision && revision !== uiRevision && $('source-editor').hidden) {
    if (!reloading) {
      reloading = true;
      try { sessionStorage.setItem(restoreKey, JSON.stringify({id:selectedId,range:$('range').value})); } catch {}
      location.reload();
    }
    throw new DOMException('Updating Visualis', 'AbortError');
  }
  return response;
}
function resetView() {
  view = null;
  clearArchive(dashboard);
}
const archiveKey = (id,span) => JSON.stringify([id,span]);
function keepArchive(next) {
  const key=archiveKey(next.id,next.span);
  archiveCache.delete(key);
  archiveCache.set(key,next);
  if(archiveCache.size>2) archiveCache.delete(archiveCache.keys().next().value);
}
function sameArchive(saved,selection,span) {
  return saved?.id===selection.id && saved.span===span && saved.version===selection.version && saved.count<=selection.count &&
    (saved.windows?.length===selection.parts?.length) &&
    (!selection.parts||selection.parts.every((part,i)=>sameArchive(saved.windows[i],part,span)));
}
async function loadArchive(selection,span,saved,signal) {
  const {id,latest,version,count,parts}=selection;
  if(!parts)return loadWindow(selection,span,saved,signal,span&&latest!=null?latest-span*60000:null);
  const since=historySince(parts,span);
  const windows=[];
  let bytes=0, rows=0;
  for(let i=0;i<parts.length;i++){
    const part=parts[i], previous=saved?.windows?.[i];
    // Keep a predecessor's terminal clock even when its series is outside the window.
    const from=since==null||part.latest==null?since:Math.min(part.latest,since);
    const cached=sameArchive(previous,part,span)&&(previous.since==null||previous.since<=from)?previous:null;
    const current=cached&&cached.count===part.count?cached:await loadWindow(part,span,cached,signal,from);
    windows.push(current);
    for(const m of current.archive.measurements){
      bytes+=measurementBytes(m);
      if(++rows>10000||bytes>16*1024*1024)throw Error('Choose a smaller window or download individual archives');
    }
  }
  return {archive:stitchArchive(parts,windows),windows,since,started:selection.started,latest,id,version,count,span};
}
async function loadWindow(selection,span,saved,signal,since){
  const {id,latest,version,count}=selection;
  const params=new URLSearchParams({latest_snapshots:'true'});
  if(since!==null)params.set('since_ms',since);
  if(saved?.cursor)params.set('after_seq',saved.cursor);
  const response=await request('archives/'+encodeURIComponent(id)+'?'+params,'GET',undefined,signal);
  const data=await response.json();
  signal.throwIfAborted();
  if(data.definitions.at(-1)?.version!==version)throw Error('Dashboard definition changed, refresh to load it');
  const archive=params.has('after_seq')?mergeWindow(saved.archive,data,since):data;
  return {archive,since,started:selection.started,latest,id,version,count,span,cursor:response.headers.get('x-visualis-cursor')};
}
function preloadOther(selected,span) {
  const visible=experimentItems.filter(e=>!e.archived);
  if(document.hidden||visible.length!==2||prefetch)return;
  const other=visible.find(e=>e.id!==selected);
  if(!other)return;
  const key=archiveKey(other.id,span);
  if(sameArchive(archiveCache.get(key),other,span))return;
  const controller=new AbortController();
  const job={key,controller};
  prefetch=job;
  job.promise=loadArchive(other,span,undefined,controller.signal).then(result=>{
    keepArchive(result);
    return result;
  }).catch(()=>null).finally(()=>{if(prefetch===job)prefetch=null;});
}
function edit(source, open = true) {
  form.reset();
  $('source-editor').hidden = !open;
  $('source-editor-title').textContent = source ? 'Edit source' : 'Add source';
  for (const field of form.querySelectorAll('input')) setFieldError(field,'');
  form.dataset.id = source?.id || '';
  form.elements.name.value = source?.name || '';
  form.elements.url.value = source?.url || '';
  form.elements.token.required = !source;
  form.elements.token.placeholder = source ? 'Required for a new URL' : '';
  $('submit').textContent = source ? 'Save changes' : 'Add source';
  if (open) form.elements.name.focus();
}
function action(label, fn) {
  const button = el('button',label,'tm-btn tm-btn--ghost tm-btn--sm');
  button.type = 'button';
  button.onclick = async () => {
    try { await fn(); } catch (error) { report(error); }
  };
  return button;
}
async function mutate(id, method, data) {
  await request('sources' + (id ? '/' + id : ''),method,data);
  if (method === 'POST' || (form.dataset.id === id && (method === 'PUT' || method === 'DELETE'))) edit(undefined,false);
  toast({title: method === 'DELETE' ? 'Source removed' : 'Source saved',timeout:4000});
  await refresh();
}
function sources(items) {
  $('sources-empty').hidden = !!items.length;
  const signature = JSON.stringify(items);
  if (signature === sourceSignature) return;
  sourceSignature = signature;
  $('sources').replaceChildren(...items.map(source => {
    const {id,name,url,enabled,last_error,last_success} = source;
    const panel = el('article','','tm-panel');
    panel.toggleAttribute('data-disabled',!enabled);
    const head = el('header','','tm-panel__head');
    const state = !enabled ? ['Disabled','disabled'] : last_error ? ['Sync error','danger'] : last_success ? ['Synced','success'] : ['Waiting','pending'];
    head.append(el('strong',name,'tm-panel__title'),el('span',state[0],'tm-badge tm-badge--' + state[1]));
    const body = el('div','','tm-panel__body');
    const status = last_success ? 'Last sync ' + formatTime(last_success) : 'Waiting for first sync';
    const detail = el('div',enabled ? last_error || status : 'Collection paused','visualis-source-status');
    detail.toggleAttribute('data-error',!!(enabled && last_error));
    body.append(el('div',url,'visualis-source-url'),detail);
    const actions = el('div','','visualis-controls');
    actions.append(action('Edit',() => edit(source)),
      action(enabled ? 'Disable' : 'Enable',() => mutate(id,'PATCH',{enabled:!enabled})),
      action('Remove',async () => {
        if (await confirmDialog({title:'Remove ' + name + '?',body:'Archived experiments will be retained.',confirm:'Remove',danger:true}))
          await mutate(id,'DELETE');
      }));
    body.append(actions);
    panel.append(head,body);
    return panel;
  }));
}

// Keep append events in the window and only the newest owner of each snapshot.
// Arrival order differs from observation order when a source reconnects.
function measurementBytes(m){
  if(!sizes.has(m))sizes.set(m,new TextEncoder().encode(JSON.stringify(m)).length);
  return sizes.get(m);
}
function mergeWindow(old, delta, since) {
  const rows = new Map(old.measurements.map(m => [m.measurement_id,m]));
  for (const m of delta.measurements) rows.set(m.measurement_id,m);
  const modes = new Map(delta.definitions.at(-1).datasets.map(d => [d.id,d.mode]));
  const snapshots = new Map(), current = [];
  for (const m of rows.values()) {
    const t = Date.parse(m.observed_at);
    const datasets = Object.keys(m.datasets);
    if ((since === null || t >= since) && (m.resources || datasets.some(id => modes.get(id)==='append'))) current.push(m);
    for (const id of datasets) {
      if (modes.get(id)!=='snapshot') continue;
      const prev = snapshots.get(id);
      if (!prev || t > prev.t || (t === prev.t && m.measurement_id > prev.m.measurement_id))
        snapshots.set(id,{t,m});
    }
    if (m.resources?.inventory) {
      const key = 'resources.inventory', prev = snapshots.get(key);
      if (!prev || t > prev.t || (t === prev.t && m.measurement_id > prev.m.measurement_id))
        snapshots.set(key,{t,m});
    }
  }
  delta.measurements = [...new Set([...snapshots.values()].map(x => x.m).concat(current))];
  let bytes = 0;
  for (const m of delta.measurements) bytes+=measurementBytes(m);
  if (current.length > 10000 || bytes > 16*1024*1024) throw Error("Choose a smaller window or download the complete archive");
  return delta;
}
async function refresh(force = false, selectionOnly = false) {
  refreshRequest?.abort();
  refreshRequest = new AbortController();
  const {signal} = refreshRequest;
  const active = refreshRequest;
  const get = path => request(path,'GET',undefined,signal);
  try {
    let nextSelection = pendingSelection || selectedId || select.value;
    if (!selectionOnly) {
      const [s,e] = await Promise.all(['sources','experiments'].map(async path => (await get(path)).json()));
      signal.throwIfAborted();
      sourceItems = s.sources;
      const firstLoad=!loaded;
      const heads=continuationViews(e.experiments);
      // Keep session order independent of the dashboard and archive sort.
      const recent=sortExperiments(heads);
      const changed = firstLoad || JSON.stringify(experimentItems) !== JSON.stringify(heads);
      if (previewArchivedId && !heads.some(x => x.id === previewArchivedId && x.archived)) previewArchivedId = '';
      const explicit = pendingSelection || previewArchivedId;
      nextSelection = chooseExperiment(recent,experimentItems,nextSelection,explicit,!pinnedRun&&following()&&currentPage==='dashboard',loaded);
      experimentItems = heads;
      loaded = true;
      sources(sourceItems);
      updateOverview();
      if (changed) {
        select.replaceChildren(...recent.filter(x=>!x.archived).map(x => new Option('',x.id)));
        renderExperiments();
        if(currentPage==='sessions')renderSessions();
        if(firstLoad)requestAnimationFrame(fitVisiblePage);
      }
    }
    // Refresh status colors even if only the freshness deadline has changed.
    const byId = new Map(experimentItems.map(x=>[x.id,x]));
    for (const option of select.options) { const item=byId.get(option.value); if(item) updateOption(option,item); }
    pendingSelection = '';
    let candidate = byId.get(nextSelection);
    if(pinnedRun&&!throughRun(candidate,pinnedRun)){
      candidate=experimentItems.find(e=>throughRun(e,pinnedRun));
    }
    if (candidate?.archived) {
      previewArchivedId = candidate.id;
      select.selectedIndex = -1;
    } else {
      previewArchivedId = '';
      if (candidate) select.value = candidate.id;
    }
    const head = candidate || (!pinnedRun&&byId.get(select.value));
    const selected = throughRun(head,pinnedRun);
    selectedView=selected;
    selectedId = head?.id || '';
    if(selectedId && !selected?.archived){try{localStorage.setItem('visualis-selected-experiment',selectedId);}catch{}}
    if (currentPage !== 'dashboard') {
      message('');
      return;
    }
    showHistory(head,selected);
    updateOverview();
    if (!selected) {
      resetView();
      showObservation(null);
      if(pinnedRun)throw Error('Dashboard unavailable for '+pinnedRun);
      message('');
      return;
    }
    const {id,count}=selected, span=Number($('range').value), key=archiveKey(id,span);
    if (!sameArchive(view,selected,span)) {
      resetView();
      const cached=archiveCache.get(key);
      if(sameArchive(cached,selected,span)){
        renderLive(cached);
        view=cached;
        keepArchive(cached);
      }
    }
    showObservation(selected,!view);
    if(!view||force||count!==view.count){
      let prepared;
      if(!view&&prefetch?.key===key)prepared=await prefetch.promise;
      signal.throwIfAborted();
      const next=sameArchive(prepared,selected,span)&&prepared.count===count
        ? prepared : await loadArchive(selected,span,view,signal);
      signal.throwIfAborted();
      renderLive(next);
      view=next;
      keepArchive(next);
    }
    showObservation(selected);
    message('');
    preloadOther(head.id,span);
  } catch (error) {
    if (error.name !== 'AbortError' && currentPage === 'dashboard' && !view) {
      $('dashboard-load').textContent = 'Could not load charts';
      $('dashboard-load').title = error.message;
    }
    report(error);
  }
  finally { if (refreshRequest === active) refreshRequest = null; }
}

$('maintenance-mode').checked=maintenance;
$('maintenance-settings').hidden=!maintenance;
const zoom=setupPanelZoom(iconAction,fitVisiblePage);
const lists={};
async function saveTag(kind,id,tag,method){
  const data=await (await request(kind+'s/'+encodeURIComponent(id)+'/tags/'+encodeURIComponent(tag),method)).json();
  await refresh();
  return data.tags;
}
for(const kind of ['session','experiment']){
  for(const th of $(kind+'-table-wrap').querySelectorAll('thead th'))th.dataset.label=th.textContent;
  const headers=Array.from($(kind+'-table-wrap').querySelectorAll('th[data-sort]'),th=>[th,th.dataset.sort]);
  const change=()=>{
    listPages[kind].page=1;
    if(kind==='session'){selectedSession='';renderSessions();}
    else renderExperiments();
    requestAnimationFrame(fitVisiblePage);
  };
  lists[kind]=createList(kind,change,saveTag);
  bindSortHeaders(headers,listSort[kind],kind+'s',change);
}
if(maintenance){
  $('maintenance-size').textContent='Reading database sizes…';
  loadMaintenance().catch(error=>{$('maintenance-size').textContent=error.message;});
}
$('maintenance-mode').onchange=async()=>{
  maintenance=$('maintenance-mode').checked;
  $('maintenance-settings').hidden=!maintenance;
  try{localStorage.setItem('visualis-maintenance',String(maintenance));}catch{}
  renderExperiments();
  if(currentPage==='sessions')renderSessions();
  requestAnimationFrame(fitVisiblePage);
  if(maintenance){
    $('maintenance-size').textContent='Reading database sizes…';
    try{await loadMaintenance();}catch(error){$('maintenance-size').textContent=error.message;}
  }
};
$('maintenance-refresh').onclick=async()=>{
  try{await loadMaintenance();}catch(error){$('maintenance-size').textContent=error.message;}
};
$('maintenance-vacuum').onclick=async()=>{
  if(maintenanceBusy||!maintenance)return;
  if(!await confirmDialog({title:'VACUUM database?',body:'Rebuild the database to reclaim free space. Collection may briefly wait for the database write lock.',confirm:'VACUUM'}))return;
  if(maintenanceBusy||!maintenance)return;
  maintenanceBusy=true;
  const button=$('maintenance-vacuum'),result=$('maintenance-result');
  button.disabled=true;
  result.textContent='VACUUM running…';
  try{
    const data=await (await request('maintenance/vacuum','POST',{})).json();
    result.textContent='Before '+mib(data.before_bytes)+' · After '+mib(data.after_bytes)+' · Reclaimed '+mib(data.before_bytes-data.after_bytes)+(data.checkpoint_complete?'':' · WAL checkpoint pending');
    await loadMaintenance();
  }catch(error){result.textContent=error.message;}
  finally{button.disabled=false;maintenanceBusy=false;}
};
validateInline(form);
$('cancel').onclick = () => { edit(undefined,false); $('new-source').focus(); };
$('new-source').onclick = $('empty-add-source').onclick = () => edit();
$('empty-source').onclick = () => {
  if(experimentItems.length&&!experimentItems.some(e=>!e.archived)){location.hash='experiments';showPage();return;}
  location.hash = 'sources';
  showPage();
  if (!sourceItems.length) edit();
};
try { $('dashboard-description').open=localStorage.getItem('visualis-description-open')==='true'; } catch {}
$('dashboard-description').addEventListener('toggle',()=>{try{localStorage.setItem('visualis-description-open',String($('dashboard-description').open));}catch{}});
window.addEventListener('resize',()=>requestAnimationFrame(fitVisiblePage));
$('session-export').onclick=async()=>{
  const id=selectedSession,button=$('session-export');
  if(!id||button.disabled)return;
  button.disabled=true;
  try{
    if(!await confirmDialog({title:'Download session summary?',body:'Contains private research results and configuration. Review before sharing.',confirm:'Download'}))return;
    const response=await request('session-exports/'+encodeURIComponent(id));
    const url=URL.createObjectURL(await response.blob());
    const link=el('a','Download');
    link.href=url;link.download=id+'-summary.json';link.click();
    setTimeout(()=>URL.revokeObjectURL(url),60000);
  }catch(error){report(error);}
  finally{button.disabled=!selectedSession;}
};
function showCatalogState(){
  if(catalogSnapshot)$('catalog-state').textContent='Fetched '+formatTime(catalogSnapshot.fetched_utc)+' · '+String(catalogSnapshot.head_commit||'unknown revision').slice(0,12);
}
let savedPollSeconds=null,pollSaveTimer=null;
async function loadServerSettings(){
  try{
    const data=await (await request('settings')).json();
    if(Number.isSafeInteger(data.poll_seconds)){
      savedPollSeconds=data.poll_seconds;
      $('poll-seconds').value=String(data.poll_seconds);
      $('poll-state').textContent='Active: '+data.poll_seconds+' s (1–3600 s, saved on the server).';
    }
  }catch(error){$('poll-state').textContent=error.message;}
}
async function savePollSeconds(){
  clearTimeout(pollSaveTimer);pollSaveTimer=null;
  const text=$('poll-seconds').value.trim();
  const raw=Number(text);
  if(!text||!Number.isInteger(raw)||raw<1||raw>3600){
    $('poll-state').textContent='Enter a whole number from 1 to 3600 seconds.';
    return;
  }
  if(raw===savedPollSeconds){
    $('poll-state').textContent='Active: '+raw+' s (1–3600 s, saved on the server).';
    return;
  }
  try{
    const data=await (await request('settings','PATCH',{poll_seconds:raw})).json();
    savedPollSeconds=data.poll_seconds;
    if($('poll-seconds').value.trim()===text)$('poll-seconds').value=String(data.poll_seconds);
    $('poll-state').textContent='Active: '+data.poll_seconds+' s (applied immediately).';
    toast({title:'Poll interval set to '+data.poll_seconds+' s',timeout:3000});
  }catch(error){$('poll-state').textContent=error.message;}
}
loadServerSettings();
$('poll-seconds').addEventListener('change',savePollSeconds);
$('poll-seconds').addEventListener('input',()=>{
  clearTimeout(pollSaveTimer);
  const text=$('poll-seconds').value.trim();
  const raw=Number(text);
  if(!text||!Number.isInteger(raw)||raw<1||raw>3600){
    $('poll-state').textContent='Enter a whole number from 1 to 3600 seconds.';
    return;
  }
  if(raw!==savedPollSeconds){
    $('poll-state').textContent='Saving '+raw+' s…';
    pollSaveTimer=setTimeout(savePollSeconds,400);
  }
});
showCatalogState();
$('catalog-refresh').onclick=async()=>{
  const button=$('catalog-refresh');button.disabled=true;
  $('catalog-state').textContent='Refreshing public catalog…';
  try{
    const next=await (await request('rank-catalog')).json();
    catalogSnapshot=next;
    try{localStorage.setItem('visualis-rank-catalog',JSON.stringify(next));}catch{}
    showCatalogState();
    if(currentPage==='sessions')renderSessions();
  }catch(error){$('catalog-state').textContent='Refresh failed · '+(catalogSnapshot?'previous catalog retained':'no live reference');report(error);}
  finally{button.disabled=false;}
};
window.addEventListener('hashchange',showPage);
$('refresh').onclick = () => refresh(true);
$('follow-new').onclick=()=>{
  if(pinnedRun){location.hash='dashboard';setFollowing(true);}
  else setFollowing(!following());
  try{localStorage.setItem(followKey,String(followPreference));}catch{}
};
$('reset-zoom').onclick = () => resetChartZoom(dashboard);
select.onchange = () => {
  previewArchivedId = ''; pendingSelection = select.value;
  if(pinnedRun)location.hash='dashboard';
  else { resetView(); refresh(true,loaded); }
};
$('run-history').onchange=event=>openExperiment(event.target.value);
$('range').onchange = () => { try{localStorage.setItem(rangeKey,$('range').value);}catch{} prefetch?.controller.abort(); prefetch=null; resetView(); refresh(true,loaded); };
document.addEventListener('visualis:themechange', () => {
  if (view && currentPage === 'dashboard') renderLive(view);
});
document.addEventListener('visualis:timezonechange', () => {
  if (view) {
    renderLive(view);
    showObservation(selectedView);
  }
  renderExperiments();
  showCatalogState();
  if(currentPage==='sessions')renderSessions();
  sourceSignature = '';
  sources(sourceItems);
});
form.onsubmit = async event => {
  event.preventDefault();
  const data = Object.fromEntries(new FormData(form));
  if (!data.token) delete data.token;
  $('submit').disabled = true;
  try { await mutate(form.dataset.id || '',form.dataset.id ? 'PUT' : 'POST',data); }
  catch (error) { report(error); }
  finally { $('submit').disabled = false; }
};
async function downloadArchive(id) {
  if (!id || !await confirmDialog({title:'Download complete history?',body:'Review and redact this private archive before publishing.',confirm:'Download'})) return;
  try {
    const response = await request('exports/' + encodeURIComponent(id));
    const url = URL.createObjectURL(await response.blob());
    const link = el('a','Download');
    link.href = url;
    link.download = id + '.json';
    link.click();
    setTimeout(() => URL.revokeObjectURL(url),60000);
  } catch (error) { report(error); }
}
showPage();
if (currentPage !== 'dashboard') refresh();
setInterval(() => { if (!document.hidden && !refreshRequest) refresh(); },5000);
setInterval(() => {
  if (!document.hidden && currentPage === 'dashboard') {
    if(selectedView) showObservation(selectedView,!view);
  }
},1000);
document.addEventListener('visibilitychange', () => {
  if (!document.hidden && !refreshRequest) refresh();
});
