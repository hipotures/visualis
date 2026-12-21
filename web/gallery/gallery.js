import {renderArchive} from '../renderer/renderer.js';
const root=document.querySelector('#dashboard'),demo=document.querySelector('#demo');
let archive=null,request=0;
async function load(){
  const rev=++request;
  try{const response=await fetch('../../examples/'+demo.value+'/archive.json');if(!response.ok)throw Error('HTTP '+response.status);const data=await response.json();if(rev!==request)return;archive=data;renderArchive(root,archive);}
  catch(e){if(rev===request)root.textContent='Cannot render dashboard: '+e.message;}
}
demo.addEventListener('change',load);
for(const event of ['visualis:themechange','visualis:timezonechange']){
  document.addEventListener(event,()=>{if(archive)try{renderArchive(root,archive)}catch(e){root.textContent=e.message;}});
}
try {
  const response = await fetch("../../examples/catalog.json");
  if (!response.ok) throw Error("Run scripts/catalog.sh before serving the site");
  for (const {slug,title} of await response.json()) {
    if (/^[A-Za-z0-9_-]{1,80}$/.test(slug)) demo.add(new Option(title,slug));
  }
  if (!demo.length) throw Error("No published dashboards");
  const initial = new URLSearchParams(location.search).get("example");
  if ([...demo.options].some(o => o.value === initial)) demo.value = initial;
  await load();
} catch (error) { root.textContent = error.message; }
