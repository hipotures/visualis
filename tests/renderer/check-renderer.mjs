import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
// Load the browser ES module without requiring a Node package or build step.
const source=await readFile(new URL('../../web/renderer/renderer.js',import.meta.url),'utf8');
const {chartPresentation,archiveModel,display,formatTime,renderTable,sortedRows,reduceKpi,utcBounds}=await import('data:text/javascript;base64,'+Buffer.from(source+'\nexport {table as renderTable,reduceKpi,utcBounds};\n').toString('base64'));
const option={xAxis:{type:'time'},yAxis:[{type:'value',min:0,max:100},{type:'value',position:'right',minInterval:1}],series:[{type:'line',step:'end'}]};
const mobile=chartPresentation(310,250,option,690000);
const closure=chartPresentation(310,250,{yAxis:{type:'value',scale:true}},0,{y:[4.999933899]});
assert.equal(closure.yAxis[0].axisLabel.formatter(4.999933899),'4.99993');
assert.ok(Math.abs(closure.yAxis[0].minInterval-0.00001)<1e-20);
const tiny=chartPresentation(310,250,{yAxis:{type:'value',scale:true}},0,{y:[4.2e-10]});
assert.equal(tiny.yAxis[0].axisLabel.formatter(4.2e-10),'4.2e-10');
assert.equal(mobile.xAxis[0].axisLabel.hideOverlap,true);
assert.equal(mobile.xAxis[0].splitNumber,2);
assert.equal(mobile.xAxis[0].axisLabel.formatter(Date.UTC(2026,11,11,12,5)),'12:05');
const warsaw=chartPresentation(310,250,option,690000,{},undefined,'Europe/Warsaw').xAxis[0].axisLabel.formatter;
assert.equal(warsaw(Date.UTC(2026,11,11,12,5)),'13:05');
assert.equal(warsaw(Date.UTC(2026,6,11,12,5)),'14:05');
assert.match(formatTime('2026-10-25T00:30:00Z','Europe/Warsaw'),/02:30:00$/);
assert.match(formatTime('2026-10-25T01:30:00Z','Europe/Warsaw',false,true),/02:30:00 GMT\+1$/);
assert.match(formatTime('2026-10-25T00:30:00Z','Europe/Warsaw',false,true),/02:30:00 GMT\+2$/);
assert.equal(mobile.yAxis[0].min,0);
assert.equal(mobile.yAxis[0].max,100);
assert.equal(mobile.yAxis[1].position,'right');
assert.equal(mobile.yAxis[1].minInterval,1);
assert.equal(mobile.dataZoom[0].disabled,true);
const shared=chartPresentation(1000,360,option,690000,{}, {
  bounds:{startValue:1000,endValue:2000}
});
assert.equal(shared.dataZoom.length,1);
assert.equal(shared.xAxis[0].min,1000);
assert.equal(shared.xAxis[0].max,2000);
assert.equal(mobile.grid.left,8);
const desktop=chartPresentation(1000,360,option,690000);
assert.equal(desktop.xAxis[0].splitNumber,8);
assert.equal(desktop.dataZoom[0].disabled,false);
assert.equal(desktop.dataZoom[0].zoomOnMouseWheel,'ctrl');
assert.equal(option.series[0].step,'end');
assert.equal(option.xAxis.axisLabel,undefined);
const heatmap=chartPresentation(310,250,{xAxis:{type:'category'},yAxis:{type:'category'},visualMap:{orient:'horizontal',bottom:0}});
assert.equal(heatmap.grid.bottom,82);
assert.equal(heatmap.xAxis[0].axisLabel.interval,'auto');
const ranking={xAxis:{type:'value'},yAxis:{type:'category',name:'Feature',inverse:true},legend:{show:false}};
const ranked=(height,count,start)=>chartPresentation(1000,height,ranking,0,{},undefined,'UTC',{count,start});
const compact=ranked(350,22,0);
const scrolled=ranked(350,22,18);
assert.equal(compact.yAxis[0].axisLabel.interval,0);
assert.equal(compact.yAxis[0].nameLocation,'start');
assert.equal(compact.dataZoom[0].yAxisIndex,0);
assert.equal(compact.dataZoom[0].filterMode,'none');
assert.equal(compact.dataZoom[0].endValue,7);
assert.equal(scrolled.dataZoom[0].startValue,14);
assert.equal(scrolled.dataZoom[0].endValue,21);
assert.equal(ranked(675,22,0).dataZoom[0].endValue,18);
assert.equal(ranked(350,6,12).dataZoom[0].show,false);
assert.equal(ranked(350,6,12).dataZoom[0].startValue,0);
assert.equal(ranked(350,6,12).dataZoom[0].endValue,5);
console.log('PASS: responsive axis labels, UTC time formatting, preserved bounds, mobile scrolling and heatmap space');
console.log('PASS: horizontal category windows, expanded row capacity and shorter snapshots');

assert.equal(mobile.grid.outerBoundsMode,'auto');
assert.equal(mobile.dataZoom[1].type,'slider');
assert.equal(display('9007199254740993',{precision:0}),'9007199254740993');
assert.equal(display(1.25e-10,{precision:2,notation:'scientific'}),'1.25e-10');
assert.equal(display(1.25,{precision:3}),'1.250');
assert.equal(display(null),'—');
const count={id:'n',type:'integer'}, counts=[{n:Number.MAX_SAFE_INTEGER},{n:2},{n:null}];
assert.equal(reduceKpi(counts,count,'last'),null);
assert.equal(reduceKpi(counts,count,'sum'),9007199254740993n);
assert.equal(reduceKpi(counts,count,'min'),2);
assert.equal(reduceKpi(counts,count,'max'),Number.MAX_SAFE_INTEGER);
assert.equal(reduceKpi([{n:null}],count,'sum'),null);
assert.equal(reduceKpi([{n:0},{n:0.25}],{...count,type:'number'},'sum'),0.25);
assert.equal(display(reduceKpi([],count,'last')),'—');
const json=async path=>JSON.parse(await readFile(new URL('../../'+path,import.meta.url),'utf8'));
for(const name of ['demo-tensor','demo-cwc','demo-benchmark']){
  const archive=await json('examples/'+name+'/archive.json');
  assert.deepEqual(archive.definitions[0],await json('protocol/examples/'+name+'/definition.json'));
  assert.deepEqual(archive.measurements[0],await json('protocol/examples/'+name+'/measurement.json'));
  const model=archiveModel(archive);
  assert.equal(model.definition.experiment_id,name);
  assert.ok([...model.rows.values()].every(rows=>rows.length));
}
const test=await json('examples/demo-tensor/archive.json');
const first=test.measurements[0];
const startedMs=Date.parse(first.observed_at), latestMs=Date.parse(test.measurements.at(-1).observed_at);
const fullRange={startedMs,latestMs,sinceMs:latestMs-6*3600000};
const shortRun=archiveModel(test,fullRange);
assert.deepEqual(utcBounds(shortRun,fullRange),{startValue:startedMs,endValue:latestMs});
assert.equal(utcBounds(shortRun,{...fullRange,sinceMs:null}),null);
assert.equal(utcBounds(shortRun,{...fullRange,sinceMs:latestMs-60000}).startValue,latestMs-60000);
const batched=structuredClone(test);
batched.measurements[0].datasets.progress[0].time=new Date(startedMs-90000).toISOString();
assert.equal(utcBounds(archiveModel(batched,fullRange),fullRange).startValue,startedMs-90000);
assert.equal(utcBounds(shortRun,{...fullRange,latestMs:startedMs}),null);
test.measurements=[{...first,measurement_id:'a',datasets:{distribution:[]}}, {...first,measurement_id:'Z'}];
assert.deepEqual(archiveModel(test).rows.get('distribution'),[]);
test.measurements[0].datasets={};
const windowed=archiveModel(test,{sinceMs:Date.parse(first.observed_at)+1});
assert.deepEqual(windowed.rows.get('distribution'), first.datasets.distribution);
assert.deepEqual(windowed.rows.get('progress'),[]);
test.measurements.push(test.measurements[0]);
assert.throws(()=>archiveModel(test),/Duplicate/);
test.measurements=[
  {...first,measurement_id:'base'},
  {...first,measurement_id:'resources',observed_at:'2026-12-16T00:00:00Z',resources:{
    cpu_pct:75,load_1m:16.5,ram_used_gib:3,ram_pct:5,gpus:{'GPU-example':{util_pct:42,vram_used_mib:1024}}
  }}
];
const withResources=archiveModel(test);
assert.equal(withResources.definition.layout.at(-1).title,'Host resources');
assert.equal(withResources.rows.get('visualis_resources_host').at(-1).load_1m,16.5);
assert.equal(withResources.rows.get('visualis_resources_host')[0].cpu_pct,null);
assert.equal(withResources.rows.get('visualis_resources_gpu0').at(-1).util_pct,42);
assert.equal(archiveModel(test,{sinceMs:Date.parse('2026-12-17T00:00:00Z')}).rows.has('visualis_resources_host'),false);
const fullGpu='GPU-6c849b47-7111-9265-9d42-ff8eddc05a2d', shortGpu='GPU-9d42ff8eddc05a2d';
test.measurements=[
  {...first,measurement_id:'inventory',observed_at:'2026-12-16T00:00:00Z',resources:{
    inventory:{cpu_model:'Fixture CPU',physical_cores:8,logical_cpus:16,ram_total_gib:64,
      gpus:{[shortGpu]:{model:'Fixture GPU',vram_total_mib:24576}}},
    gpus:{[fullGpu]:{util_pct:80,vram_used_mib:1024}}
  }},
  {...first,measurement_id:'extended',observed_at:'2026-12-16T00:00:30Z',resources:{
    gpus:{[shortGpu]:{util_pct:90,vram_used_mib:2048,power_w:350,fan_pct:42,gpu_mhz:2775}}
  }}
];
const extended=archiveModel(test);
assert.deepEqual(extended.rows.get('visualis_resources_gpu0').map(row=>row.power_w),[null,350]);
assert.equal(extended.rows.has('visualis_resources_gpu1'),false);
const extendedWindow=archiveModel(test,{sinceMs:Date.parse('2026-12-16T00:00:30Z')});
assert.equal(extendedWindow.definition.layout.at(-1).panels.at(-1).title,'Fixture GPU · 24 GiB VRAM');
assert.equal(extendedWindow.rows.get('visualis_resources_gpu0')[0].gpu_mhz,2775);
// Legacy host resources do not allocate extra hardware datasets or charts.
assert.equal(withResources.rows.has('visualis_resources_host_hw'),false);
assert.equal(withResources.definition.layout.at(-1).panels[0].widgets.length,4);
// Asymmetric 2-CCD host with frequencies, temperatures and RAPL power.
test.measurements=[
  {...first,measurement_id:'hw1',observed_at:'2026-12-16T00:00:00Z',resources:{
    cpu_pct:40,load_1m:3.2,ram_used_gib:8,ram_pct:12.5,gpus:{},
    inventory:{cpu_model:'Fixture Dual CCD',physical_cores:16,logical_cpus:32,ram_total_gib:64,gpus:{},
      l3_domains:[
        {id:'ccd0',label:'CCD0 (96 MiB)',l3_size_kib:98304,physical_cores:8,logical_cpus:16},
        {id:'ccd1',label:'CCD1 (32 MiB)',l3_size_kib:32768,physical_cores:8,logical_cpus:16}
      ]},
    ccd_freq_mhz:{ccd0:5020,ccd1:3410},
    cpu_temp_c:{tctl:58.5,tccd1:49.0,tccd2:42.25}
  }},
  {...first,measurement_id:'hw2',observed_at:'2026-12-16T00:00:30Z',resources:{
    cpu_pct:55,load_1m:5.0,ram_used_gib:9,ram_pct:14,gpus:{},
    ccd_util_pct:{ccd0:78.4,ccd1:31.6},
    ccd_freq_mhz:{ccd0:5210,ccd1:4100},
    ccd_l3_used_mib:{ccd0:22.5,ccd1:31.0},
    ccd_mbm_mb_s:{ccd0:1420.5,ccd1:380.2},
    cpu_temp_c:{tctl:64.0,tccd1:56.5,tccd2:45.0},
    pkg_watt:112.5,
    cor_watt:79.2
  }}
];
const hwModel=archiveModel(test);
const systemPanel=hwModel.definition.layout.at(-1).panels[0];
const cpuPanel=hwModel.definition.layout.at(-1).panels[1];
assert.equal(systemPanel.title,'System · 64 GiB RAM');
assert.equal(systemPanel.columns,2);
assert.equal(systemPanel.widgets.length,4);
assert.equal(cpuPanel.title,'Fixture Dual CCD · 16 cores · 32 logical CPUs');
assert.equal(cpuPanel.columns,2);
assert.equal(cpuPanel.widgets.length,6);
const widgetById=id=>hwModel.definition.widgets.find(w=>w.id===id);
assert.deepEqual(widgetById('visualis_resources_host_ccd_util').option.series.map(s=>s.name),['CCD0 (96 MiB)','CCD1 (32 MiB)']);
assert.deepEqual(widgetById('visualis_resources_host_ccd_freq').option.series.map(s=>s.name),['CCD0 (96 MiB)','CCD1 (32 MiB)']);
assert.deepEqual(widgetById('visualis_resources_host_ccd_l3_used').option.series.map(s=>s.name),['CCD0 (96 MiB)','CCD1 (32 MiB)']);
assert.deepEqual(widgetById('visualis_resources_host_ccd_mbm').option.series.map(s=>s.name),['CCD0 (96 MiB)','CCD1 (32 MiB)']);
assert.deepEqual(widgetById('visualis_resources_host_cpu_temp').option.series.map(s=>s.name),['Tctl','Tccd1 (CCD0)','Tccd2 (CCD1)']);
assert.deepEqual(widgetById('visualis_resources_host_cpu_power').option.series.map(s=>s.name),['PkgWatt','CorWatt']);
assert.equal(widgetById('visualis_resources_host_cpu_pct').option.series[0].showSymbol,false);
assert.equal(widgetById('visualis_resources_host_cpu_temp').option.series[0].showSymbol,false);
assert.equal(hwModel.rows.get('visualis_resources_host_hw')[0].util_ccd0,null);
assert.equal(hwModel.rows.get('visualis_resources_host_hw')[1].util_ccd0,78.4);
assert.equal(hwModel.rows.get('visualis_resources_host_hw')[1].l3_ccd1,31.0);
assert.equal(hwModel.rows.get('visualis_resources_host_hw')[1].mbm_ccd0,1420.5);
assert.equal(hwModel.rows.get('visualis_resources_host_hw')[1].pkg_watt,112.5);
// Single-CCD host omits CCD utilization chart and labels CPU frequency as 'CPU'.
test.measurements=[
  {...first,measurement_id:'single1',observed_at:'2026-12-16T00:00:00Z',resources:{
    cpu_pct:20,load_1m:1.0,ram_used_gib:4,ram_pct:10,gpus:{},
    ccd_util_pct:{ccd0:20},
    ccd_freq_mhz:{ccd0:3800}
  }}
];
const singleModel=archiveModel(test);
assert.equal(singleModel.definition.widgets.some(w=>w.id==='visualis_resources_host_ccd_util'),false);
assert.deepEqual(singleModel.definition.widgets.find(w=>w.id==='visualis_resources_host_ccd_freq').option.series.map(s=>s.name),['CPU']);
assert.equal(singleModel.definition.widgets.some(w=>w.id==='visualis_resources_host_cpu_temp'),false);
assert.equal(singleModel.definition.widgets.some(w=>w.id==='visualis_resources_host_cpu_power'),false);
console.log('PASS: fixtures match, exact strings, precision, nulls, snapshot order, predecessor window and duplicate rejection');


// Exercise the real table view lifecycle without a browser/build dependency.
class TableNode {
  constructor(tag){this.tagName=tag;this.children=[];this.listeners={};this.attributes={};this.open=false;this.className='';}
  append(...nodes){this.children.push(...nodes);}
  replaceChildren(...nodes){this.children=nodes;}
  createTHead(){const h=new TableNode('thead');this.append(h);return h;}
  insertRow(){const row=new TableNode('tr');this.append(row);return row;}
  createTBody(){const body=new TableNode('tbody');this.append(body);return body;}
  setAttribute(k,v){this.attributes[k]=v;}
  addEventListener(k,f){this.listeners[k]=f;}
  removeEventListener(k,f){if(this.listeners[k]===f)delete this.listeners[k];}
  toggle(open){this.open=open;this.listeners.toggle?.();}
}
const prefs=new Map();
globalThis.document={createElement:tag=>new TableNode(tag),createDocumentFragment:()=>new TableNode('fragment')};
globalThis.localStorage={getItem:k=>prefs.get(k)??null,setItem:(k,v)=>prefs.set(k,v)};
const widget={id:'summary',title:'Completed and current trials',datasets:['summary']};
const columns=[{id:'policy',type:'string'},{id:'start_rank',type:'integer'},{id:'wall_s',type:'number',unit:'s',precision:3}];
const firstTable=new TableNode('details');
const tableView=renderTable(firstTable,widget,columns);
assert.equal(firstTable.open,false);
const node=firstTable.children[0].children[0];
assert.match(node.className,/visualis-data-table/);
const headers=node.children[0].children[0].children;
assert.equal(headers[1].children[0].textContent,'start rank');
assert.equal(headers[1].className,'visualis-col-num');
assert.equal(headers[1].attributes.scope,'col');
assert.equal(headers[2].className,'visualis-col-num');
assert.equal(headers[0].className,'');
tableView.update({rows:new Map([['summary',[{policy:'frontier-ml',start_rank:41,wall_s:91.758}]]])});
firstTable.toggle(true);
const cells=node.children[1].children[0].children[0].children;
assert.match(cells[1].className,/visualis-col-num/);
assert.match(cells[2].className,/visualis-col-num/);
assert.equal(cells[2].textContent,'91.758');
tableView.update({rows:new Map([['summary',[
  {policy:'B',start_rank:100,wall_s:91.758},{policy:'A',start_rank:2,wall_s:2},{policy:'C',start_rank:10,wall_s:10}
]]])});
headers[1].children[0].onclick();
assert.equal(headers[1].attributes['aria-sort'],'ascending');
assert.deepEqual(node.children[1].children[0].children.map(row=>row.children[1].textContent),['2','10','100']);
headers[1].children[0].onclick();
assert.equal(headers[1].attributes['aria-sort'],'descending');
assert.deepEqual(node.children[1].children[0].children.map(row=>row.children[1].textContent),['100','10','2']);
assert.deepEqual(sortedRows([null,2,100,10],{key:'value',direction:'descending'},v=>v),[100,10,2,null]);
tableView.dispose();
const rankTable=new TableNode('details');
const rankView=renderTable(rankTable,widget,[{id:'best_rank',type:'integer'}]);
const rankHeader=rankTable.children[0].children[0].children[0].children[0].children[0];
assert.equal(rankHeader.children[0].textContent,'Rank');
assert.equal(rankHeader.title,'Lowest verified rank reported so far');
rankView.dispose();
const nextTable=new TableNode('details');
const nextView=renderTable(nextTable,{...widget},columns);
assert.equal(nextTable.open,true,'same table on another experiment remembers open');
const unrelated=new TableNode('details');
const unrelatedView=renderTable(unrelated,{...widget,title:'Other table'},columns);
assert.equal(unrelated.open,false,'unrelated tables remain independent');
unrelatedView.dispose();
nextTable.open=false; // switch before the asynchronous toggle event arrives
nextView.dispose();
const third=new TableNode('details');
const thirdView=renderTable(third,widget,columns);
assert.equal(third.open,false,'closing a table persists before switching');
third.toggle(true);thirdView.dispose();
// A fresh module instance emulates a page reload, retaining only browser storage.
const fresh=await import('data:text/javascript;base64,'+Buffer.from(source+'\nexport {table as renderTable};\n// reload').toString('base64'));
const reloaded=new TableNode('details');
fresh.renderTable(reloaded,widget,columns).dispose();
assert.equal(reloaded.open,true,'table preference survives a reload');
const css=await readFile(new URL('../../web/renderer/renderer.css',import.meta.url),'utf8');
assert.match(css,/\.visualis-data-table\s*\{width:max-content;table-layout:auto\}/);
assert.match(css,/\.visualis-data-table \.visualis-col-num\s*\{text-align:right\}/);
delete globalThis.document;delete globalThis.localStorage;
console.log('PASS: compact table columns, aligned numeric headers, independent and durable expansion preferences');
