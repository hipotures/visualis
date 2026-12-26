// Shared shell for live monitoring and static examples.
{
const root=document.documentElement,body=document.body;
const mode=body.dataset.shell;
const pages=[
  {url:'#dashboard',label:'Dashboard',view:'dashboard',current:true},
  {url:'#sessions',label:'Sessions',view:'sessions',count:'nav-sessions'},
  {url:'#experiments',label:'Experiments',view:'experiments',count:'nav-experiments'},
  {url:'#sources',label:'Sources',view:'sources',count:'nav-sources'}
];
const themes=['Light','Dark','Coffee'];
const gear='<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M9.5 2h5l.5 3 2 1 2.5-1.5 2.5 4-2.5 2v3l2.5 2-2.5 4L17 18l-2 1-.5 3h-5L9 19l-2-1-2.5 1.5-2.5-4 2.5-2v-3L2 8.5l2.5-4L7 6l2-1z"/><circle cx="12" cy="12" r="3"/></svg>';
// All navigation labels and URLs are repository-owned constants.
function navItem({url,label,current,view,count}) {
  return `<li><a class="tm-nav__item" href="${url}"${current?' aria-current="page"':''}${view?' data-view="'+view+'"':''}><span class="tm-nav__label">${label}</span>${count?'<span class="visualis-nav-count" id="'+count+'">—</span>':''}</a></li>`;
}
const list=mode==='live'?pages:[{url:'./',label:'Dashboard examples',current:true}];
const section=mode==='live'?'Workspace':'Dashboards';
document.getElementById('topbar').innerHTML=`
  <a class="tm-brand" href="${mode==='live'?'#dashboard':'./'}"><span class="visualis-brand-icon" aria-hidden="true"></span><span class="brand-text">Visualis</span></a>
  <span class="visualis-shell-spacer"></span>
  ${mode==='live'?'<select id="range" class="tm-select tm-input--sm visualis-global-range" aria-label="Chart time window" title="Chart time window"><option value="15">15m</option><option value="60">1h</option><option value="360" selected>6h</option><option value="1440">24h</option><option value="0">All</option></select>':''}
  <fieldset class="tm-segmented tm-segmented--sm${mode==='live'?'':' hide-sm'}" id="themes" aria-label="Theme"><legend class="tm-sr-only">Theme</legend>
    ${themes.map(l=>`<label class="tm-segmented__option"><input type="radio" name="tm-theme" value="${l.toLowerCase()}">${l}</label>`).join('')}
  </fieldset>
  <button class="tm-btn tm-btn--ghost tm-btn--icon visualis-settings-top" type="button" aria-label="Settings" aria-haspopup="dialog" data-tm-tip="Settings" data-visualis-settings>${gear}</button>`;
document.getElementById('rail').innerHTML=`<div class="tm-nav__section tm-label">${section}</div>
  <ul class="tm-nav">${list.map(navItem).join('')}</ul>
  <button class="tm-btn tm-btn--ghost visualis-settings-rail" type="button" aria-haspopup="dialog" data-visualis-settings>${gear} Settings</button>`;
{
  const browserZone=new Intl.DateTimeFormat().resolvedOptions().timeZone;
  const zones=new Set(['Europe/Warsaw',...(Intl.supportedValuesOf?.('timeZone')||[])]);
  const storageKey='visualis-time-zone';
  let choice='UTC';
  try{
    const saved=localStorage.getItem(storageKey);
    if(saved==='local'||zones.has(saved))choice=saved;
  }catch{}
  root.dataset.visualisTimeZone=choice==='local'?browserZone:choice;

  const dialog=document.createElement('dialog');
  dialog.className='tm-dialog';
  dialog.setAttribute('aria-labelledby','visualis-settings-title');
  // Keep the native picker here. The Mechanics fallback appends its list
  // outside the modal, where the browser makes it inert.
  dialog.innerHTML=`
    <header class="tm-dialog__head"><h2 class="tm-dialog__title" id="visualis-settings-title">Settings</h2></header>
    <div class="tm-dialog__body">
      <div class="tm-field">
        <label class="tm-label" for="visualis-time-zone">Time zone</label>
        <select class="tm-select" id="visualis-time-zone" aria-describedby="visualis-time-zone-hint" data-tm-enhanced autofocus></select>
        <small class="tm-field__hint" id="visualis-time-zone-hint">Used for dashboard times. Saved in this browser.</small>
      </div>
      ${mode==='live'?'<div class="tm-field"><label class="tm-label" for="poll-seconds">Source poll interval (seconds)</label><div class="visualis-controls"><input class="tm-input" id="poll-seconds" type="number" min="1" max="3600" step="1" value="10"><button class="tm-btn" type="button" id="poll-save">Save</button></div><small class="tm-field__hint" id="poll-state" role="status">1–3600 s. Saved on the server and applied immediately.</small></div>':''}
      ${mode==='live'?'<div class="tm-field"><label class="tm-label">Rank catalog</label><button class="tm-btn" type="button" id="catalog-refresh">Refresh catalog</button><small class="tm-field__hint" id="catalog-state" role="status">Live catalog not loaded</small></div>':''}
      ${mode==='live'?'<div class="tm-field"><label><input type="checkbox" id="maintenance-mode"> Maintenance</label><div id="maintenance-settings" hidden><p id="maintenance-size" class="tm-meta" role="status"></p><button class="tm-btn" type="button" id="maintenance-refresh">Refresh sizes</button> <button class="tm-btn" type="button" id="maintenance-vacuum">VACUUM</button><p id="maintenance-result" role="status"></p></div></div>':''}
    </div>
    <form method="dialog" class="tm-dialog__foot"><button class="tm-btn">Done</button></form>`;
  const select=dialog.querySelector('select');
  select.add(new Option('UTC','UTC'));
  select.add(new Option('Browser time zone ('+browserZone+')','local'));
  for(const zone of [...zones].sort())select.add(new Option(zone,zone));
  select.value=choice;
  select.addEventListener('change',()=>{
    choice=select.value;
    root.dataset.visualisTimeZone=choice==='local'?browserZone:choice;
    try{localStorage.setItem(storageKey,choice)}catch{}
    document.dispatchEvent(new CustomEvent('visualis:timezonechange'));
  });
  body.append(dialog);
  dialog.addEventListener('click',event=>{if(event.target===dialog)dialog.close();});
  document.querySelectorAll('[data-visualis-settings]').forEach(button=>{
    button.addEventListener('click',()=>dialog.showModal());
  });
}
function setTheme(t,save=false){
  if(!themes.some(l=>l.toLowerCase()===t))return;
  root.setAttribute('data-tm-theme',t);
  document.querySelectorAll('input[name=tm-theme]').forEach(i=>i.checked=i.value===t);
  if(save){
    try{localStorage.setItem('tm-theme',t)}catch(e){}
    document.dispatchEvent(new CustomEvent('visualis:themechange',{detail:t}));
  }
}
let initial=new URLSearchParams(location.search).get('theme');
try{initial=initial||localStorage.getItem('tm-theme')}catch(e){}
if(!themes.some(l=>l.toLowerCase()===initial))initial=matchMedia('(prefers-color-scheme: dark)').matches?'dark':'light';
setTheme(initial);
document.getElementById('themes').addEventListener('change',e=>setTheme(e.target.value,true));
}
