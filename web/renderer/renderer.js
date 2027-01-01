// Shared renderer for protocol v1. All DOM text is inserted as textContent.
const allowedCharts = new Set(['line','bar','scatter','heatmap','pie','boxplot','candlestick','effectScatter']);
const list = x => Array.isArray(x) ? x : x == null ? [] : [x];
const forbidden = new Set(['__proto__','prototype','constructor']);

const timeZone=()=>document.documentElement.dataset.visualisTimeZone||'UTC';
const timeFormats=new Map();
export function formatTime(value, zone=timeZone(), clockOnly=false, showOffset=false) {
  const key=JSON.stringify([zone,clockOnly,showOffset]);
  if(!timeFormats.has(key)){
    timeFormats.set(key,new Intl.DateTimeFormat('en-GB',{
      timeZone:zone,hour:'2-digit',minute:'2-digit',hourCycle:'h23',
      ...(!clockOnly&&{year:'numeric',month:'short',day:'2-digit',second:'2-digit'}),
      ...(showOffset&&{timeZoneName:'shortOffset'})
    }));
  }
  return timeFormats.get(key).format(typeof value==='string'?Date.parse(value):value);
}

function tokens() {
  const style = getComputedStyle(document.documentElement);
  const css = name => style.getPropertyValue('--tm-' + name).trim();
  const text = {fontFamily:css('font-mono'), fontWeight:500, fontSize:11, color:css('text')};
  return {text, muted:{...text,color:css('text-2')}, css,
    colors:Array.from({length:8},(_,i)=>css('chart-'+(i+1)))};
}
function el(tag, cls, text) {
  const node=document.createElement(tag); if(cls)node.className=cls;
  if(text!==undefined)node.textContent=String(text); return node;
}
const sortCollator=new Intl.Collator(undefined,{numeric:true,sensitivity:'base'});
export function sortedRows(rows,state,value){
  if(!state.key)return rows;
  const direction=state.direction==='descending'?-1:1;
  return Array.from(rows,row=>({row,value:value(row,state.key)})).sort((a,b)=>{
    const x=a.value,y=b.value;
    if(x==null||y==null)return x==null?(y==null?0:1):-1;
    const comparison=typeof x==='string'&&typeof y==='string'?sortCollator.compare(x,y):x<y?-1:x>y?1:0;
    return direction*comparison;
  }).map(entry=>entry.row);
}
export function readTableSort(key,fallback={key:null,direction:'ascending'}){
  try{
    const saved=JSON.parse(localStorage.getItem('visualis-sort:'+key));
    if(typeof saved?.key==='string'&&['ascending','descending'].includes(saved.direction))return saved;
  }catch{}
  return {...fallback};
}
export function bindSortHeaders(headers,state,storageKey,changed){
  const controls=headers.map(([th,key])=>{
    const button=el('button','tm-sort',th.textContent),icon=el('span','tm-sort__icon');
    button.type='button';
    icon.setAttribute('aria-hidden','true');
    button.append(icon);th.replaceChildren(button);
    button.onclick=()=>{
      state.direction=state.key===key&&state.direction==='ascending'?'descending':'ascending';
      state.key=key;
      try{localStorage.setItem('visualis-sort:'+storageKey,JSON.stringify(state));}catch{}
      update();
      changed();
    };
    return {th,key,icon};
  });
  function update(){
    for(const {th,key,icon} of controls){
      const active=state.key===key;
      th.setAttribute('aria-sort',active?state.direction:'none');
      icon.textContent=active?(state.direction==='ascending'?'▲':'▼'):'↕';
    }
  }
  update();
}
function optionsSafe(value, depth=0, parent='') {
  if(depth>32)throw Error('Option nesting too deep');
  if(typeof value==='string' && (value.includes('<') || /javascript:|data:|image:|https?:\/\//i.test(value)))
    throw Error('External or HTML content is not allowed');
  if(!value || typeof value!=='object')return;
  for(const [k,v] of Object.entries(value)){
    if(['__proto__','prototype','constructor','renderItem','formatter','dataset','source','graphic','rich','link','url','image','backgroundColor','color','textStyle','toolbox','aria','dataZoom','media','baseOption','options','animation','universalTransition','optionToContent'].includes(k))
      throw Error('Unsupported or platform-owned option: '+k);
    if(k==='tooltip'&&parent!=='encode')throw Error('Use encode.tooltip for tooltip dimensions');
    if(k==='data'&&!['markLine','markPoint','markArea'].includes(parent))throw Error('Data must come from a dataset');
    optionsSafe(v,depth+1,Array.isArray(value)?parent:k);
  }
}
function checkRows(rows,dataset) {
  if(!Array.isArray(rows))throw Error('Dataset rows must be an array');
  let firstTime=Infinity;
  for(const row of rows) {
    if(!row||typeof row!=='object'||Array.isArray(row)||Object.keys(row).length!==dataset.dimensions.length)throw Error('Invalid row');
    for(const d of dataset.dimensions) {
      if(!Object.hasOwn(row,d.id))throw Error('Missing dimension '+d.id);
      const v=row[d.id];
      if(v===null && d.nullable)continue;
      if(d.type==='time'){
        const time=typeof v==='string'&&v.endsWith('Z')?Date.parse(v):NaN;
        if(!Number.isFinite(time))throw Error('Invalid dimension '+d.id);
        firstTime=Math.min(firstTime,time);
        continue;
      }
      const ok=d.type==='integer'?Number.isSafeInteger(v):d.type==='number'?typeof v==='number'&&Number.isFinite(v):typeof v===d.type;
      if(!ok||d.min!=null&&v<d.min||d.max!=null&&v>d.max)throw Error('Invalid dimension '+d.id);
      if(d.quantization!=null){const q=(v-(d.origin??0))/d.quantization;if(!Number.isFinite(q)||Math.abs(q-Math.round(q))>Math.max(1e-8,Math.abs(q)*Number.EPSILON*4))throw Error('Invalid quantization '+d.id);}
    }
  }
  return firstTime;
}
function canonical(v){return JSON.stringify(v,(_k,x)=>x&&typeof x==='object'&&!Array.isArray(x)?Object.fromEntries(Object.keys(x).sort().map(k=>[k,x[k]])):x);}
function uniqueMap(items,key) {
  const map=new Map();for(const x of items){if(map.has(x[key]))throw Error('Duplicate '+key);map.set(x[key],x);}return map;
}
function withResources(definition,datasets,rows,measurements,visible) {
  const readings=visible.filter(m=>m.resources);
  if(!readings.length)return definition;
  const inventory=measurements.findLast(m=>m.resources?.inventory)?.resources.inventory;
  const gpuKey=id=>/^GPU-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(id)
    ?'GPU-'+id.replaceAll('-','').slice(-16).toLowerCase():id;
  const capacity=value=>Number.isFinite(value)?tick(value,4)+' GiB':null;
  const widgets=[...definition.widgets];
  const widgetIds=new Set(widgets.map(widget=>widget.id));
  const panels=[];
  const nextId=(ids,base)=>{
    let id=base;
    for(let n=1;ids.has(id);n++)id=base+'_'+n;
    return id;
  };
  const addPanel=(key,title,fields,select)=>{
    const dataset=nextId(datasets,'visualis_resources_'+key);
    datasets.set(dataset,{id:dataset,mode:'append',dimensions:[{id:'time',type:'time'},
      ...fields.map(([id,label,unit])=>({id,label,unit,type:'number',nullable:true,precision:2}))]});
    rows.set(dataset,visible.map(m=>{
      const sample=select(m);
      return {time:m.observed_at,...Object.fromEntries(fields.map(([id])=>[id,sample?.[id]??null]))};
    }));
    const chartIds=fields.map(([field,label,unit])=>{
      const id=nextId(widgetIds,'visualis_resources_'+key+'_'+field);
      widgetIds.add(id);
      widgets.push({id,title:label,kind:'chart',datasets:[dataset],option:{
        xAxis:{type:'time'},yAxis:{type:'value',name:unit,min:0,...(unit==='%'&&{max:100})},
        series:[{type:'line',name:label,showSymbol:false,symbolSize:4,connectNulls:false,encode:{x:'time',y:field}}]
      }});
      return id;
    });
    panels.push({title,columns:2,widgets:chartIds});
  };
  const hostTitle=[
    inventory?.cpu_model||'Host',
    inventory?.physical_cores!=null&&inventory.physical_cores+' cores',
    inventory?.logical_cpus!=null&&inventory.logical_cpus+' logical CPUs',
    inventory?.ram_total_gib!=null&&capacity(inventory.ram_total_gib)+' RAM'
  ].filter(Boolean).join(' · ');
  const systemTitle=[
    'System',
    inventory?.ram_total_gib!=null&&capacity(inventory.ram_total_gib)+' RAM'
  ].filter(Boolean).join(' · ');
  const processorTitle=[
    inventory?.cpu_model||'Processor',
    inventory?.physical_cores!=null&&inventory.physical_cores+' cores',
    inventory?.logical_cpus!=null&&inventory.logical_cpus+' logical CPUs'
  ].filter(Boolean).join(' · ');
  // Build optional multi-series Linux/AMD processor charts in their own panel, separate from system and GPU.
  const domainLabels=new Map((inventory?.l3_domains||[]).map(d=>[d.id,d.label]));
  const ccdKeysFor=field=>{
    const keys=new Set();
    for(const m of readings){
      const map=m.resources?.[field];
      if(map&&typeof map==='object')for(const [k,v] of Object.entries(map))if(v!=null)keys.add(k);
    }
    return [...keys].sort((a,b)=>sortCollator.compare(a,b));
  };
  const ccdUtilKeys=ccdKeysFor('ccd_util_pct');
  const ccdFreqKeys=ccdKeysFor('ccd_freq_mhz');
  const ccdL3Keys=ccdKeysFor('ccd_l3_used_mib');
  const ccdMbmKeys=ccdKeysFor('ccd_mbm_mb_s');
  const tempKeys=ccdKeysFor('cpu_temp_c').sort((a,b)=>{
    if(a==='tctl')return -1;
    if(b==='tctl')return 1;
    return sortCollator.compare(a,b);
  });
  const hasPkgWatt=readings.some(m=>m.resources?.pkg_watt!=null);
  const hasCorWatt=readings.some(m=>m.resources?.cor_watt!=null);
  const hwDims=[];
  const hwCharts=[];
  const ccdLabel=(key,single)=>{
    if(single)return 'CPU';
    return domainLabels.get(key)||key.toUpperCase();
  };
  const tempLabel=key=>{
    if(key==='tctl')return 'Tctl';
    const ccd=key.match(/^tccd(\d+)$/);
    if(ccd){
      const n=Number(ccd[1]);
      const ccdCount=Math.max(ccdUtilKeys.length,ccdFreqKeys.length,inventory?.l3_domains?.length||0);
      return ccdCount>=2?`Tccd${n} (CCD${n-1})`:`Tccd${n}`;
    }
    return key.replace(/_/g,' ').replace(/^[a-z]/,c=>c.toUpperCase());
  };
  if(ccdUtilKeys.length>=2){
    const series=ccdUtilKeys.map(key=>{
      const col='util_'+key, label=ccdLabel(key,false);
      hwDims.push({id:col,label,unit:'%',type:'number',nullable:true,precision:2,get:m=>m.resources?.ccd_util_pct?.[key]??null});
      return {col,label};
    });
    hwCharts.push({id:'ccd_util',title:'CCD utilization',unit:'%',max:100,series});
  }
  if(ccdFreqKeys.length>=1){
    const single=ccdFreqKeys.length===1;
    const series=ccdFreqKeys.map(key=>{
      const col='freq_'+key, label=ccdLabel(key,single);
      hwDims.push({id:col,label,unit:'MHz',type:'number',nullable:true,precision:0,get:m=>m.resources?.ccd_freq_mhz?.[key]??null});
      return {col,label};
    });
    hwCharts.push({id:'ccd_freq',title:'CPU frequency',unit:'MHz',series});
  }
  if(ccdL3Keys.length>=1){
    const single=ccdL3Keys.length===1;
    const series=ccdL3Keys.map(key=>{
      const col='l3_'+key, label=ccdLabel(key,single);
      hwDims.push({id:col,label,unit:'MiB',type:'number',nullable:true,precision:1,get:m=>m.resources?.ccd_l3_used_mib?.[key]??null});
      return {col,label};
    });
    hwCharts.push({id:'ccd_l3_used',title:'L3 cache occupancy',unit:'MiB',series});
  }
  if(ccdMbmKeys.length>=1){
    const single=ccdMbmKeys.length===1;
    const series=ccdMbmKeys.map(key=>{
      const col='mbm_'+key, label=ccdLabel(key,single);
      hwDims.push({id:col,label,unit:'MB/s',type:'number',nullable:true,precision:1,get:m=>m.resources?.ccd_mbm_mb_s?.[key]??null});
      return {col,label};
    });
    hwCharts.push({id:'ccd_mbm',title:'Memory bandwidth',unit:'MB/s',series});
  }
  if(tempKeys.length>=1){
    const series=tempKeys.map(key=>{
      const col='temp_'+key, label=tempLabel(key);
      hwDims.push({id:col,label,unit:'°C',type:'number',nullable:true,precision:1,get:m=>m.resources?.cpu_temp_c?.[key]??null});
      return {col,label};
    });
    hwCharts.push({id:'cpu_temp',title:'CPU temperature',unit:'°C',series});
  }
  if(hasPkgWatt||hasCorWatt){
    const series=[];
    if(hasPkgWatt){
      hwDims.push({id:'pkg_watt',label:'PkgWatt',unit:'W',type:'number',nullable:true,precision:1,get:m=>m.resources?.pkg_watt??null});
      series.push({col:'pkg_watt',label:'PkgWatt'});
    }
    if(hasCorWatt){
      hwDims.push({id:'cor_watt',label:'CorWatt',unit:'W',type:'number',nullable:true,precision:1,get:m=>m.resources?.cor_watt??null});
      series.push({col:'cor_watt',label:'CorWatt'});
    }
    hwCharts.push({id:'cpu_power',title:'CPU power',unit:'W',series});
  }
  addPanel('host',hwCharts.length?systemTitle:hostTitle,[
    ['cpu_pct','CPU utilization','%'],['load_1m','Load average (1 min)',''],
    ['ram_used_gib','RAM used','GiB'],['ram_pct','RAM utilization','%']
  ],m=>m.resources);
  if(hwCharts.length){
    const hwDataset=nextId(datasets,'visualis_resources_host_hw');
    datasets.set(hwDataset,{id:hwDataset,mode:'append',dimensions:[
      {id:'time',type:'time'},
      ...hwDims.map(({id,label,unit,type,nullable,precision})=>({id,label,unit,type,nullable,precision}))
    ]});
    rows.set(hwDataset,visible.map(m=>({
      time:m.observed_at,
      ...Object.fromEntries(hwDims.map(d=>[d.id,d.get(m)]))
    })));
    const hwPanelWidgets=[];
    for(const chart of hwCharts){
      const id=nextId(widgetIds,'visualis_resources_host_'+chart.id);
      widgetIds.add(id);
      widgets.push({id,title:chart.title,kind:'chart',datasets:[hwDataset],option:{
        xAxis:{type:'time'},
        yAxis:{type:'value',name:chart.unit,min:0,...(chart.max!=null&&{max:chart.max})},
        series:chart.series.map(({col,label})=>({
          type:'line',name:label,showSymbol:false,symbolSize:4,connectNulls:false,encode:{x:'time',y:col}
        }))
      }});
      hwPanelWidgets.push(id);
    }
    panels.push({title:processorTitle,columns:2,widgets:hwPanelWidgets});
  }
  const devices=new Map();
  for(const m of readings) for(const [id,sample] of Object.entries(m.resources.gpus||{})){
    const key=gpuKey(id);
    if(!devices.has(key))devices.set(key,{ids:new Set(),fields:new Set()});
    const device=devices.get(key);
    device.ids.add(id);
    Object.keys(sample).forEach(field=>device.fields.add(field));
  }
  const metrics=[
    ['util_pct','GPU utilization','%'],['vram_used_mib','VRAM used','MiB'],
    ['temp_c','GPU temperature','°C'],['power_w','Board power','W'],
    ['power_limit_w','Power limit','W'],['gpu_mhz','Graphics clock','MHz'],
    ['memory_mhz','Memory clock','MHz'],['fan_pct','Fan speed','%'],
    ['pcie_gen','PCIe generation',''],['pcie_width','PCIe lanes',''],
    ['pcie_rx_mb_s','PCIe receive','MB/s'],['pcie_tx_mb_s','PCIe transmit','MB/s']
  ];
  [...devices.keys()].sort().forEach((gpu,index)=>{
    const {ids,fields}=devices.get(gpu), card=inventory?.gpus?.[gpu];
    const total=card?.vram_total_mib==null?null:capacity(card.vram_total_mib/1024);
    const title=[card?.model||gpu,total&&total+' VRAM'].filter(Boolean).join(' · ');
    const aliases=[...ids];
    addPanel('gpu'+index,title,metrics.filter(([field])=>fields.has(field)),m=>{
      const gpus=m.resources?.gpus;
      return gpus?.[gpu]??gpus?.[aliases.find(id=>Object.hasOwn(gpus,id))];
    });
  });
  return {...definition,widgets,layout:[...definition.layout,{title:'Host resources',panels}]};
}
export function archiveModel(archive,{sinceMs=null}={}) {
  if(archive.protocol_version!==1)throw Error('Unsupported protocol version');
  const definitions=uniqueMap(archive.definitions,'version');
  const definition=[...definitions.values()].sort((a,b)=>b.version-a.version)[0];
  if(!definition||definition.experiment_id!==archive.experiment_id)throw Error('Missing definition');
  const datasets=uniqueMap(definition.datasets,'id'), rows=new Map([...datasets.keys()].map(k=>[k,[]]));
  for(const d of definitions.values()){
    if(d.experiment_id!==archive.experiment_id||d.protocol_version!==1)throw Error('Incompatible definition');
    for(const dataset of d.datasets){
      if(forbidden.has(dataset.id)||dataset.dimensions.some(x=>forbidden.has(x.id)))throw Error('Reserved identifier');
      const current=datasets.get(dataset.id);
      if(current&&canonical(dataset)!==canonical(current))throw Error('Incompatible dataset '+dataset.id);
    }
  }
  // Late arrivals need a full sort. Parse each timestamp once and reuse it
  // for both experiment rows and the host resource window.
  const timed=archive.measurements.map(m=>({m,time:Date.parse(m.observed_at)}));
  timed.sort((a,b)=>a.time-b.time||
    (a.m.measurement_id<b.m.measurement_id?-1:Number(a.m.measurement_id>b.m.measurement_id)));
  const seen=new Set(), measurements=[], visible=[];
  let firstRowMs=Infinity;
  for(const {m,time} of timed){
    if(seen.has(m.measurement_id))throw Error('Duplicate measurement_id');
    seen.add(m.measurement_id);
    const d=definitions.get(m.definition_version);
    if(!d||!Number.isFinite(time)||m.experiment_id!==archive.experiment_id||m.protocol_version!==1)throw Error('Measurement/definition mismatch');
    const active=sinceMs===null||time>=sinceMs;
    measurements.push(m);
    if(active)visible.push(m);
    for(const [id,values] of Object.entries(m.datasets)){
      const old=d.datasets.find(x=>x.id===id);if(!old)throw Error('Unknown dataset '+id);
      const first=checkRows(values,old);
      const current=datasets.get(id);if(!current)continue;
      if(active)firstRowMs=Math.min(firstRowMs,first);
      if(current.mode==='snapshot')rows.set(id,[...values]);
      else if(active)values.forEach(row=>rows.get(id).push(row));
    }
  }
  return {definition:withResources(definition,datasets,rows,measurements,visible),datasets,rows,measurements,firstRowMs};
}

// A time window is an upper bound on the visible duration. Batches may
// contain events earlier than the first observation that reported them.
function utcBounds(model,{sinceMs,startedMs,latestMs}) {
  if(!Number.isFinite(sinceMs))return null;
  const endValue=latestMs??Date.parse(model.measurements.at(-1)?.observed_at);
  const startValue=Number.isFinite(startedMs)
    ?Math.max(sinceMs,Math.min(startedMs,model.firstRowMs)):sinceMs;
  return endValue>startValue?{startValue,endValue}:null;
}

// Precision affects presentation only. Exact strings never pass through Number.
export function display(value, dim={}) {
  if(value == null)return '—';
  if(dim.type==='time')return formatTime(value);
  if(typeof value !== 'number')return String(value);
  if(dim.notation === 'scientific')return value.toExponential(dim.precision);
  if(dim.precision != null)return value.toFixed(dim.precision);
  return String(value);
}
export function tick(value, precision=6) {
  if(typeof value!=='number'||!Number.isFinite(value))return String(value??'');
  const n = Math.abs(value);
  if(n && (n<0.001 || n>=100000)) {
    const [digits, exponent]=value.toExponential(precision-1).split('e');
    return Number(digits)+'e'+exponent;
  }
  return String(Number(value.toPrecision(precision)));
}

// A duration such as latency can also be measured in seconds. Only the
// declared run clocks (or the CLI defaults for a single run) track progress.
function isClock(definition,dim) {
  const fields=definition.continuation?definition.continuation.elapsed:['wall','elapsed_s'];
  return dim.unit==='s'&&['number','integer'].includes(dim.type)&&fields?.includes(dim.id);
}

function elapsedBounds(model,seconds) {
  if(!Number.isFinite(seconds)||seconds<0)return null;
  // Use one end point even for sparse event plots. Stitched clocks already
  // include completed segments and exclude the pauses between them.
  let end=0;
  for(const dataset of model.datasets.values()){
    for(const dim of dataset.dimensions){
      if(!isClock(model.definition,dim))continue;
      for(const row of model.rows.get(dataset.id)){
        const value=row[dim.id];
        if(Number.isFinite(value))end=Math.max(end,value);
      }
    }
  }
  return end>0?{startValue:seconds?Math.max(0,end-seconds):0,endValue:end}:null;
}

function elapsedAxes(option,bindings,definition) {
  return list(option.xAxis).map((axis,index)=>{
    if((axis.type??'value')!=='value')return false;
    const series=bindings.filter((_,i)=>(option.series[i].xAxisIndex??0)===index);
    return series.length>0&&series.every(({channels:{x}})=>x?.length===1&&isClock(definition,x[0]));
  });
}

export function chartPresentation(width,height,option,timeSpan=0,magnitudes={},timeline,zone='UTC',categoryView) {
  const narrow=width<480, gap=narrow?8:16;
  const xAxes=list(option.xAxis), yAxes=list(option.yAxis);
  const xTime=xAxes.some(a=>a.type==='time');
  const date=new Intl.DateTimeFormat('en-GB',{
    timeZone:zone,
    ...(timeSpan>=86400000?{day:'2-digit',month:'short'}:{}),
    ...(timeSpan<7*86400000?{hour:'2-digit',minute:'2-digit',hourCycle:'h23'}:{}),
    ...(timeSpan<300000?{second:'2-digit'}:{})
  });
  const result={useUTC:true};
  function adapt(axis,horizontal,index) {
    const time=axis.type==='time', category=axis.type==='category';
    const right=axis.position==='right'||(!axis.position&&index===1);
    const density=horizontal?(time?(narrow?105:100):85):60;
    const count=Math.floor((horizontal?width:height-70)/density);
    const axisLabel={...axis.axisLabel,fontSize:11,hideOverlap:true,margin:6};
    const magnitude=magnitudes[horizontal?'x':'y']?.[index]||0;
    const valueAxis=!axis.type||axis.type==='value';
    const clock=horizontal&&timeline?.clockAxes?.[index]&&timeline.elapsed;
    const minStep=valueAxis&&!clock&&magnitude&&!axis.interval&&axis.min==null&&axis.max==null
      ?10**(Math.floor(Math.log10(magnitude))-5):0;
    if(time)Object.assign(axisLabel,{formatter:value=>date.format(value),showMinLabel:false,showMaxLabel:false});
    else if(clock){
      // Round labels only. The last observation can be a fractional second.
      const digits=Math.max(0,Math.min(12,2-Math.floor(Math.log10(clock.endValue-clock.startValue))));
      Object.assign(axisLabel,{showMinLabel:true,showMaxLabel:true,formatter:v=>String(Number(v.toFixed(digits)))});
    }else if(category)Object.assign(axisLabel,{
      interval:axisLabel.interval??(categoryView&&!horizontal?0:'auto'),
      width:horizontal?width/3:width*(categoryView&&narrow?0.53:0.36),overflow:'truncate'
    });
    else axisLabel.formatter=value=>tick(value,axis.interval||axis.min!=null||axis.max!=null?12:6);
    return {
      ...axis, axisLabel,
      ...(timeline?.bounds&&horizontal&&time&&axis.min==null&&axis.max==null
        ?{min:timeline.bounds.startValue,max:timeline.bounds.endValue}:{}),
      ...(clock?{min:clock.startValue,max:clock.endValue}:{}),
      ...(minStep?{minInterval:Math.max(axis.minInterval||0,minStep)}:{}),
      ...(category?{}:{splitNumber:axis.splitNumber??Math.max(2,Math.min(time?8:6,count))}),
      nameLocation:axis.nameLocation??(horizontal?'middle':categoryView&&axis.inverse?'start':'end'),
      nameGap:axis.nameGap??(horizontal?26:10),
      nameTextStyle:{...(!horizontal?{align:right?'right':'left'}:{}),...axis.nameTextStyle,fontSize:11},
    };
  }
  if(xAxes.length)result.xAxis=xAxes.map((a,i)=>adapt(a,true,i));
  if(yAxes.length)result.yAxis=yAxes.map((a,i)=>adapt(a,false,i));
  if(xAxes.length&&yAxes.length){
    const map=list(option.visualMap).some(v=>v.orient==='horizontal'&&(v.bottom!==undefined||v.top===undefined));
    const legend=option.legend?.show!==false;
    const names=yAxes.some(a=>a.name);
    result.grid={...option.grid,left:gap,right:gap,top:(legend?36:12)+(names?20:0),bottom:(map?82:20)+(xTime?(timeline?8:34):0),
      outerBoundsMode:'auto',outerBoundsContain:'all'};
    delete result.grid.containLabel;
    if(xTime){
      result.dataZoom=[{type:'inside',filterMode:'none',disabled:narrow,zoomOnMouseWheel:'ctrl',
        moveOnMouseWheel:false,moveOnMouseMove:false,preventDefaultMouseMove:false}];
      if(!timeline)result.dataZoom.push({type:'slider',filterMode:'none',bottom:6,height:18,
        showDetail:false,brushSelect:true,showDataShadow:false});
    }
    if(categoryView){
      const {count,start}=categoryView;
      const visible=Math.min(count,Math.max(1,Math.floor((height-result.grid.top-result.grid.bottom-30)/30)));
      const first=Math.min(start,count-visible);
      result.grid.outerBounds={left:16,right:gap,top:0,bottom:0};
      if(count>visible)result.grid.right+=18;
      result.dataZoom=[{
        id:'category-window',type:'slider',yAxisIndex:0,orient:'vertical',filterMode:'none',
        startValue:first,endValue:Math.max(0,first+visible-1),rangeMode:['value','value'],
        show:count>visible,zoomLock:true,right:4,width:14,showDetail:false,brushSelect:false,showDataShadow:false
      }];
    }
  }
  return result;
}

function seriesOption(option,t) {
  const {css,text,muted,colors}=t;
  option.color=colors;
  option.backgroundColor='transparent';
  option.textStyle=text;
  option.animation=false;
  option.legend={show:option.series.length>1||option.series[0].type==='pie',...option.legend,
    type:'scroll',top:2,left:8,right:8,itemWidth:14,itemHeight:8,
    textStyle:muted,pageTextStyle:muted,pageIconColor:muted.color,inactiveColor:css('text-disabled')};
  for(const map of list(option.visualMap)){
    map.textStyle=muted;
    if(!map.pieces)map.inRange={...map.inRange,color:[css('surface-alt'),colors[0]]};
  }
  for(const [key,axes] of [['xAxis',option.xAxis],['yAxis',option.yAxis]]){
    list(axes).forEach((a,i)=>{
      a.axisLabel={...a.axisLabel,...(a.type==='category'?text:muted)};
      a.nameTextStyle={...a.nameTextStyle,...muted};
      a.axisLine={show:key==='xAxis',...a.axisLine,lineStyle:{color:css('ink')}};
      a.axisTick={show:false,...a.axisTick};
      a.splitLine={show:key==='yAxis'&&!i&&a.type!=='category',...a.splitLine,lineStyle:{color:css('chart-grid')}};
    });
  }
  option.series.forEach((s,i)=>{
    if(s.type==='line'){
      s.showSymbol??=false;
      s.emphasis={...s.emphasis,disabled:true};
      s.lineStyle={width:1.75,type:['solid','dashed','dotted','dashed'][i%4],...s.lineStyle};
      if(s.areaStyle)s.areaStyle={opacity:Number(css('chart-fill-opacity')),...s.areaStyle};
    }
    if(s.type==='bar')s.barMaxWidth??=36;
    if(s.type==='heatmap')s.label={show:true,...s.label,...text};
    if(s.type==='scatter')s.symbol??=i%2?'diamond':'circle';
    if(s.markLine){
      const color=css('chart-threshold');
      s.markLine.symbol??='none';
      s.markLine.lineStyle={type:'dashed',width:1,...s.markLine.lineStyle,color};
      s.markLine.label={...text,color,backgroundColor:css('surface'),position:'insideStartTop',
        formatter:p=>p.name||tick(p.value),...s.markLine.label};
    }
    s.labelLayout={hideOverlap:true,...s.labelLayout};
  });
}

function resolve(dims,key) {
  const found=typeof key==='number'?dims[key]:dims.find(d=>d.id===key);
  if(!found)throw Error('Unknown encoded dimension '+key);
  return found;
}

function timeWindow(widget,model,bounds) {
  if(!bounds)return;
  const {series,xAxis}=widget.option;
  let latest=-Infinity;
  for(const s of series){
    if(list(xAxis)[s.xAxisIndex??0]?.type!=='time')return;
    const id=widget.datasets[s.datasetIndex??0];
    const dims=model.datasets.get(id).dimensions;
    const time=resolve(dims,list(s.encode.x)[0]);
    if(time.type!=='time')return;
    const values=list(s.encode.y).map(key=>resolve(dims,key));
    for(const row of model.rows.get(id)){
      if(values.some(d=>row[d.id]==null))continue;
      const stamp=Date.parse(row[time.id]);
      if(stamp>=bounds.startValue&&stamp<=bounds.endValue)return {empty:false};
      if(stamp<bounds.startValue)latest=Math.max(latest,stamp);
    }
  }
  return {empty:true,latest};
}

function chartWidget(host,widget,model,theme,timeline) {
  const option=structuredClone(widget.option);
  optionsSafe(option);
  if(!option.series?.length||option.series.some(s=>!allowedCharts.has(s.type)))throw Error('Unsupported chart series');
  const datasets=widget.datasets.map(id=>model.datasets.get(id));
  const categories=datasets.map(()=>new Set());
  const bindings=option.series.map(s=>{
    const i=s.datasetIndex??0;
    if(!Number.isInteger(i)||!datasets[i])throw Error('Invalid datasetIndex');
    const dims=datasets[i].dimensions;
    const channels=Object.fromEntries(Object.entries(s.encode).map(([k,v])=>[k,list(v).map(key=>resolve(dims,key))]));
    for(const key of ['x','y']){
      const axis=list(option[key+'Axis'])[s[key+'AxisIndex']??0];
      if(axis?.type==='category')for(const d of channels[key]||[])categories[i].add(d);
    }
    const fields=channels.tooltip??[...new Set(Object.values(channels).flat())];
    return {i,dims,fields,channels};
  });
  const live=el('span','tm-sr-only');
  live.setAttribute('aria-live','polite');
  host.after(live);
  host.tabIndex=0;
  seriesOption(option,theme);
  const axisTrigger=option.series.every(s=>['line','bar','boxplot','candlestick'].includes(s.type));
  const readout=items=>list(items).flatMap(p=>{
    const b=bindings[p.seriesIndex];
    if(!b||!Array.isArray(p.value))return [p.name||''];
    const name=option.series[p.seriesIndex].name;
    const values=b.fields.map(d=>{
      const v=p.value[b.dims.indexOf(d)];
      const label=d.label||d.id;
      const prefix=d.type==='time'||name?.toLowerCase()===label.toLowerCase()?'':label+' ';
      return prefix+display(v,d)+(d.unit&&v!=null?' '+d.unit:'');
    });
    return [(name?name+'  ':'')+values.join(' · ')];
  }).join('\n');
  option.tooltip={trigger:axisTrigger?'axis':'item',renderMode:'richText',confine:true,
    formatter:items=>readout(items).replace(/[{}]/g,'').replace(/ · /g,host.clientWidth<480?'\n':' · '),
    textStyle:theme.text,backgroundColor:theme.css('surface'),borderColor:theme.css('ink'),borderWidth:2,
    axisPointer:{type:'line',lineStyle:{color:theme.css('chart-axis')}}};

  const points=datasets.reduce((total,d)=>total+model.rows.get(d.id).length,0);
  const chart=echarts.init(host,null,{renderer:points>3000?'canvas':'svg'});
  const linked=timeline&&list(option.xAxis).some(a=>a.type==='time');
  const clockAxes=timeline?elapsedAxes(option,bindings,model.definition):[];
  const hasClock=clockAxes.includes(true);
  const noData=el('span','visualis-chart-empty tm-meta','No data in this window');
  noData.hidden=true;
  if(linked)host.append(noData);
  const yAxes=list(option.yAxis), categoryAxis=yAxes[0];
  const horizontalBars=yAxes.length===1&&categoryAxis.type==='category'&&
    categoryAxis.min==null&&categoryAxis.max==null&&option.series.every(s=>{
      const xAxis=list(option.xAxis)[s.xAxisIndex??0];
      return s.type==='bar'&&xAxis&&[undefined,'value','log'].includes(xAxis.type);
    });
  host.setAttribute('aria-label',widget.title+(horizontalBars
    ?'. Use up or down arrows to inspect categories.'
    :'. Use left or right arrows to inspect data.'));
  const applyZoom=range=>chart.dispatchAction({type:'dataZoom',dataZoomIndex:0,...range},{silent:true});
  if(linked)chart.on('datazoom',()=>{
    const zoom=chart.getOption().dataZoom[0];
    if(!Number.isFinite(zoom.startValue)||!Number.isFinite(zoom.endValue))return;
    timeline.range={startValue:zoom.startValue,endValue:zoom.endValue};
    for(const peer of timeline.peers)if(peer!==applyZoom)peer(timeline.range);
  });
  let span=0, cursor=-1, data=[], width=host.clientWidth, height=host.clientHeight;
  let magnitudes={};
  let lastRows=[];
  let lastBounds;
  let lastElapsed;
  let lastZone;
  let orderedCategories=[];
  const categoryZoom=()=>horizontalBars?chart.getOption()?.dataZoom?.[0]:undefined;
  const presentation=()=>{
    const categoryView=horizontalBars?{count:orderedCategories.length,start:categoryZoom()?.startValue??0}:undefined;
    const window=hasClock?{clockAxes,elapsed:timeline.elapsed,bounds:timeline.bounds}:linked?timeline:undefined;
    const result=chartPresentation(width,height,option,span,magnitudes,window,timeZone(),categoryView);
    for(const zoom of result.dataZoom||[])if(zoom.type==='slider')Object.assign(zoom,{
      borderColor:theme.css('chart-grid'),backgroundColor:theme.css('surface-alt'),
      fillerColor:theme.colors[0]+'33',handleStyle:{color:theme.css('ink'),borderColor:theme.css('ink')}
    });
    return result;
  };
  const update=(next,window)=>{
    const rows=datasets.map(d=>next.rows.get(d.id));
    const bounds=linked?timeline.bounds:null;
    const elapsed=hasClock?timeline.elapsed:null;
    const boundsChanged=bounds?.startValue!==lastBounds?.startValue||bounds?.endValue!==lastBounds?.endValue||
      elapsed?.startValue!==lastElapsed?.startValue||elapsed?.endValue!==lastElapsed?.endValue;
    const zone=timeZone();
    const zoneChanged=lastZone!==zone;
    lastZone=zone;
    lastBounds=bounds;
    lastElapsed=elapsed;
    const sameRows=lastRows.length&&rows.every((r,i)=>r.length===lastRows[i].length&&r.every((row,j)=>row===lastRows[i][j]));
    noData.hidden=!window?.empty;
    if(sameRows){
      if(boundsChanged||zoneChanged){
        chart.setOption(presentation());
        if(linked&&timeline.range)applyZoom(timeline.range);
      }
      return;
    }
    let min=Infinity,max=-Infinity;
    const dataset=datasets.map(({id,dimensions},i)=>{
      const source=rows[i].map(row=>dimensions.map(d=>{
        const v=row[d.id];
        if(v==null)return null;
        if(d.type==='time'){
          const time=Date.parse(v);
          min=Math.min(min,time);max=Math.max(max,time);
        }
        // Numeric categories are labels, never ordinal indices.
        return categories[i].has(d)?String(v):v;
      }));
      return {source,sourceHeader:false,dimensions:dimensions.map(d=>({
        name:d.id,type:categories[i].has(d)?'ordinal':d.type==='time'?'time':['integer','number'].includes(d.type)?'float':'ordinal'
      }))};
    });
    span=max>=min?max-min:0;
    if(horizontalBars){
      const labels=new Set();
      for(const {i,dims,channels} of bindings){
        const col=dims.indexOf(channels.y[0]);
        for(const row of dataset[i].source)if(row[col]!=null)labels.add(row[col]);
      }
      orderedCategories=[...labels];
    }
    magnitudes={x:[],y:[]};
    bindings.forEach(({i,dims,channels},si)=>{
      for(const key of ['x','y']){
        const index=option.series[si][key+'AxisIndex']??0;
        const axis=list(option[key+'Axis'])[index];
        if(!axis||axis.type&&axis.type!=='value')continue;
        for(const dim of channels[key]||[]){
          if(!['integer','number'].includes(dim.type))continue;
          const column=dims.indexOf(dim);
          let magnitude=magnitudes[key][index]||0;
          for(const row of dataset[i].source) magnitude=Math.max(magnitude,Math.abs(row[column]));
          magnitudes[key][index]=magnitude;
        }
      }
    });
    // Merge data only on refresh. ECharts keeps legend selection, zoom and visualMap range.
    chart.setOption({...(!data.length?option:{}),dataset,...presentation()});
    if(linked){
      timeline.peers.add(applyZoom);
      if(timeline.range)applyZoom(timeline.range);
    }
    data=dataset;
    lastRows=rows;
  };
  const observer=new ResizeObserver(()=>{
    if(width===host.clientWidth&&height===host.clientHeight)return;
    width=host.clientWidth;height=host.clientHeight;
    chart.resize();chart.setOption(presentation());
  });
  const hide=()=>chart.dispatchAction({type:'hideTip'});
  host.addEventListener('keydown',e=>{
    if(e.key==='Escape'){hide();return;}
    const points=data[bindings[0].i]?.source;
    const directions=horizontalBars?['ArrowUp','ArrowDown','ArrowLeft','ArrowRight']:['ArrowLeft','ArrowRight'];
    if(!points?.length||![...directions,'Home','End'].includes(e.key))return;
    e.preventDefault();
    cursor=e.key==='Home'?0:e.key==='End'?points.length-1:Math.max(0,Math.min(points.length-1,cursor+(['ArrowRight','ArrowDown'].includes(e.key)?1:-1)));
    const zoom=categoryZoom();
    if(zoom?.show){
      const {dims,channels}=bindings[0];
      const index=orderedCategories.indexOf(points[cursor][dims.indexOf(channels.y[0])]);
      const size=zoom.endValue-zoom.startValue;
      if(index<zoom.startValue||index>zoom.endValue){
        const first=index<zoom.startValue?index:index-size;
        if(first>=0)applyZoom({startValue:first,endValue:first+size});
      }
    }
    live.textContent=readout({seriesIndex:0,value:points[cursor]});
    chart.dispatchAction({type:'showTip',seriesIndex:0,dataIndex:cursor});
  });
  host.addEventListener('blur',hide);
  observer.observe(host);
  window.addEventListener('scroll',hide,{passive:true});
  return {update,dispose(){
    if(linked)timeline.peers.delete(applyZoom);
    noData.remove();
    window.removeEventListener('scroll',hide);observer.disconnect();chart.dispose();
  }};
}

function deferredChart(host,summary,widget,theme,timeline) {
  let chart, model, window, compact, failed=false;
  const placeholder=el('div','visualis-chart-wait tm-meta','Chart renders when visible');
  host.append(placeholder);
  const mount=()=>{
    if(chart||!model||failed||host.hidden)return;
    observer.disconnect();
    placeholder.remove();
    try {
      chart=chartWidget(host,widget,model,theme,timeline);
      chart.update(model,window);
    }catch(error){
      chart?.dispose();
      chart=null;
      failed=true;
      host.replaceChildren(el('div','visualis-chart-wait tm-meta','Unable to render chart: '+error.message));
    }
  };
  const observer=new IntersectionObserver(entries=>{
    if(entries.some(entry=>entry.isIntersecting))mount();
  },{rootMargin:'120px'});
  observer.observe(host);
  return {
    expand(){host.hidden=false;mount();},
    close(){host.hidden=compact;},
    update(next){
      model=next;
      window=timeWindow(widget,next,timeline?.bounds);
      // Keep the initial height until the experiment or window changes.
      if(compact===undefined){
        compact=!!window?.empty;
        host.hidden=compact;
        summary.hidden=!compact;
      }
      if(compact){
        const last=window?.latest;
        const when=Number.isFinite(last)?' · Last point '+formatTime(last):'';
        summary.textContent=window?.empty?'No data in this window'+when:'Data available · Expand to view';
        summary.title=summary.textContent;
      }
      chart?.update(next,window);
    },
    dispose(){observer.disconnect();chart?.dispose();}
  };
}

function reduceKpi(rows,d,method) {
  if(method==='last')return rows.at(-1)?.[d.id];
  let value=null;
  for(const row of rows){
    let next=row[d.id];
    if(next==null)continue;
    if(method==='sum'&&d.type==='integer')next=BigInt(next);
    if(value===null)value=next;
    else if(method==='max')value=Math.max(value,next);
    else if(method==='min')value=Math.min(value,next);
    else value+=next;
  }
  return value;
}

function kpi(item,w,cols) {
  const d=resolve(cols,w.field);
  const number=el('div','tm-kpi__value');
  item.append(number);
  return {update(model){
    const value=reduceKpi(model.rows.get(w.datasets[0]),d,w.reduce);
    number.textContent=display(value,d);
    if(d.unit&&value!=null)number.append(el('span','tm-kpi__unit',' '+d.unit));
  }};
}
// A table preference belongs to the logical widget, not a particular run.
// Use the title and dataset IDs as well as the widget ID to separate unrelated tables.
const tablePreferences=new Map();
const tablePreferenceKey=w=>'visualis-table-open-v1:'+JSON.stringify([w.id,w.title,w.datasets]);
function tableOpen(key){
  try{
    const saved=localStorage.getItem(key);
    if(saved==='true'||saved==='false')return saved==='true';
  }catch{}
  return tablePreferences.get(key)??false;
}
function rememberTableOpen(key,open){
  tablePreferences.set(key,open);
  try{localStorage.setItem(key,String(open));}catch{}
}
const numericColumn=d=>d.type==='number'||d.type==='integer';
function table(item,w,cols) {
  const key=tablePreferenceKey(w);
  item.open=tableOpen(key);
  let savedOpen=item.open;
  const saveOpen=()=>{
    if(item.open!==savedOpen){savedOpen=item.open;rememberTableOpen(key,savedOpen);}
  };
  const wrap=el('div','tm-table-wrap tm-table-wrap--flush visualis-table-wrap');
  const table=el('table','tm-table visualis-data-table'),head=table.createTHead().insertRow(),body=table.createTBody();
  const headers=[];
  const sort=readTableSort(key);
  if(!cols.some(d=>d.id===sort.key))sort.key=null;
  for(const d of cols){
    const isRank=w.id==='summary'&&w.datasets[0]==='summary'&&d.id==='best_rank';
    const th=el('th',numericColumn(d)?'visualis-col-num':'',(isRank?'Rank':d.label||d.id.replace(/_/g,' '))+(d.unit?' ('+d.unit+')':''));
    if(isRank)th.title='Lowest verified rank reported so far';
    th.setAttribute('scope','col');head.append(th);headers.push([th,d.id]);
  }
  const note=el('div','tm-meta');
  wrap.append(table);item.append(wrap,note);
  const render=model=>{
    const rows=model.rows.get(w.datasets[0]);
    const dimension=cols.find(d=>d.id===sort.key);
    const ordered=sortedRows(rows,sort,(row,id)=>{
      const value=row[id];
      return dimension?.type==='time'&&value!=null?Date.parse(value):value;
    });
    note.textContent=rows.length>200?(sort.key?'First 200 of ':'Latest 200 of ')+rows.length+' rows':rows.length?'':'No rows';
    const fragment=document.createDocumentFragment();
    for(const row of sort.key?ordered.slice(0,200):ordered.slice(-200)){
      const tr=el('tr');
      for(const d of cols)tr.append(el('td',numericColumn(d)?'tm-num visualis-col-num':'',display(row[d.id],d)));
      fragment.append(tr);
    }
    body.replaceChildren(fragment);
  };
  let model;
  bindSortHeaders(headers,sort,key,()=>{if(model)render(model);});
  const onToggle=()=>{saveOpen();if(item.open&&model)render(model);};
  item.addEventListener('toggle',onToggle);
  return {
    update(next){model=next;if(item.open)render(next);},
    // Capture the synchronous open property even if a dashboard switch occurs
    // before the browser delivers its asynchronous toggle event.
    dispose(){saveOpen();item.removeEventListener('toggle',onToggle);}
  };
}

function build(root,model,views,timeline,showOverview) {
  const {definition}=model,theme=tokens();
  const widgets=uniqueMap(definition.widgets,'id'),used=new Set();
  if(showOverview){
    const title=el('header','tm-page-head__text'),status=el('p','tm-meta tm-mono');
    title.append(el('h1','tm-page-title',definition.title));
    if(definition.description)title.append(el('p','tm-subtitle',definition.description));
    title.append(status);root.append(title);
    views.push({update(next){
      const last=next.measurements.at(-1);
      status.textContent=last?(last.status||'unknown')+' · '+formatTime(last.observed_at):'No measurements';
    }});
  }
  for(const sec of definition.layout){
    const section=el('section','visualis-section');
    const heading=el('h2','tm-region__title',sec.title);
    if(!showOverview&&definition.layout.length===1)heading.classList.add('tm-sr-only');
    section.append(heading);root.append(section);
    let strip;
    for(const panel of sec.panels){
      const tiles=panel.widgets.every(id=>widgets.get(id)?.kind==='kpi');
      let grid;
      if(tiles){
        if(!strip){
          const region=el('div','tm-region');
          strip=el('div','tm-cells visualis-kpi-strip');
          region.append(strip);section.append(region);
        }
        grid=strip;
      }else{
        strip=null;
        const onlyTables=panel.widgets.every(id=>widgets.get(id)?.kind==='table');
        const region=el('article','tm-region');
        if(!onlyTables){
          const head=el('header','tm-region__head');
          head.append(el('h3','tm-region__title',panel.title));
          region.append(head);
        }
        grid=el('div','tm-panel-grid visualis-grid');
        grid.dataset.columns=String(Math.min(panel.columns,panel.widgets.length));
        region.append(grid);section.append(region);
      }
      for(const id of panel.widgets){
        if(used.has(id)||!widgets.has(id))throw Error('Invalid widget placement '+id);
        used.add(id);
        const w=widgets.get(id),item=el('div',w.kind==='kpi'?'tm-kpi':'tm-panel');
        const heading=el('header',w.kind==='kpi'?'':'tm-panel__head');
        if(w.kind==='table'){
          const details=el('details','visualis-table-details');
          details.append(el('summary','tm-panel__head',w.title));
          if(w.description)details.append(el('p','tm-panel__subtitle',w.description));
          item.append(details);grid.append(item);
          views.push(table(details,w,model.datasets.get(w.datasets[0]).dimensions));
          continue;
        }
        heading.append(el('h4',w.kind==='kpi'?'tm-kpi__label':'tm-panel__title',w.title));
        item.append(heading);grid.append(item);
        if(w.description)item.append(el('p','tm-panel__subtitle',w.description));
        const cols=model.datasets.get(w.datasets[0]).dimensions;
        if(w.kind==='kpi')views.push(kpi(item,w,cols));
        else if(w.kind==='chart'){
          const host=el('div','visualis-chart');
          const summary=el('p','tm-meta visualis-chart-summary');
          summary.hidden=true;
          const expand=el('button','tm-btn tm-btn--ghost tm-btn--sm tm-btn--icon');
          expand.type='button';
          expand.setAttribute('aria-label','Expand chart');
          expand.setAttribute('title','Expand');
          expand.dataset.tmTip='Expand';
          const expandSvg=document.createElementNS('http://www.w3.org/2000/svg','svg');
          expandSvg.setAttribute('class','tm-icon');
          expandSvg.setAttribute('viewBox','0 0 16 16');
          expandSvg.setAttribute('fill','none');
          expandSvg.setAttribute('stroke','currentColor');
          expandSvg.setAttribute('stroke-width','1.5');
          expandSvg.setAttribute('aria-hidden','true');
          const expandPath=document.createElementNS('http://www.w3.org/2000/svg','path');
          expandPath.setAttribute('d','M2 6V2h4M10 2h4v4M14 10v4h-4M6 14H2v-4');
          expandSvg.append(expandPath);
          expand.append(expandSvg);
          const dialog=el('dialog','tm-dialog visualis-dialog');
          const close=el('button','tm-btn tm-btn--ghost tm-btn--sm','Close');
          const header=el('header','tm-panel__head');
          header.append(el('h4','tm-panel__title',w.title),close);
          dialog.append(header);dialog.setAttribute('aria-label',w.title);
          heading.append(expand);
          item.append(summary,host,dialog);
          const chart=deferredChart(host,summary,w,theme,timeline);
          expand.onclick=()=>{dialog.append(host);dialog.showModal();chart.expand();};
          close.onclick=()=>dialog.close();
          dialog.onclose=()=>{item.insertBefore(host,dialog);chart.close();};
          views.push(chart);
        }else throw Error('Unsupported widget type');
      }
    }
  }
  if(used.size!==widgets.size)throw Error('Unplaced widgets');
}
const sessions=new WeakMap();
export function resetChartZoom(root) {
  const timeline=sessions.get(root)?.timeline;
  if(!timeline)return;
  timeline.range=null;
  for(const peer of timeline.peers)peer({start:0,end:100});
}
export function clearArchive(root){
  for(const view of sessions.get(root)?.views||[])view.dispose?.();
  sessions.delete(root);root.replaceChildren();
}
export function renderArchive(root,archive,options={}) {
  const model=archiveModel(archive,options);
  const showOverview=options.showOverview!==false;
  const key=canonical([model.definition,document.documentElement.dataset.tmTheme,!!options.sharedTime,showOverview]);
  let session=sessions.get(root);
  try{
    if(session?.key!==key){
      clearArchive(root);
      session={key,views:[],timeline:options.sharedTime?{range:null,peers:new Set()}:null};
      sessions.set(root,session);
      build(root,model,session.views,session.timeline,showOverview);
    }
    if(session.timeline){
      session.timeline.bounds=utcBounds(model,options);
      session.timeline.elapsed=elapsedBounds(model,options.elapsedWindowS);
    }
    for(const view of session.views)view.update(model);
  }catch(error){clearArchive(root);throw error;}
}
