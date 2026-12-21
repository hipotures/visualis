// Verify the shared shell contract without a frontend dependency or build pipeline.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
const shell=readFileSync('web/assets/shell.js','utf8');
for(const [mode,page,base] of [['live','','.'],['gallery','','..']]){
  const elements=Object.fromEntries(['topbar','rail','main','themes'].map(id=>[id,{innerHTML:'',appendChild(){},addEventListener(name,fn){this[name]=fn;}}]));
  const radios=['light','dark','coffee'].map(value=>({value,checked:false}));
  const trigger={addEventListener(name,fn){this[name]=fn;}};
  const timeZone={options:[],add(option){this.options.push(option);},addEventListener(name,fn){this[name]=fn;}};
  const dialog={querySelector(){return timeZone;},setAttribute(){},addEventListener(){},showModal(){this.open=true;}};
  let theme,saved,notification,event;
  const document={
    documentElement:{dataset:{},setAttribute(k,v){assert.equal(k,'data-tm-theme');theme=v;}},
    body:{dataset:{shell:mode,page,root:base},append(){}},
    getElementById(id){return elements[id];},
    querySelectorAll(selector){return selector==='[data-visualis-settings]'?[trigger]:radios;},
    createElement(tag){return tag==='dialog'?dialog:{};},
    dispatchEvent(e){notification=e.detail;event=e.type;}
  };
  runInNewContext(shell,{document,window:{},location:{search:''},URLSearchParams,
    localStorage:{getItem(key){return key==='tm-theme'?'dark':mode==='gallery'?'Europe/Warsaw':null;},setItem(k,v){saved=v;}},
    matchMedia(){return {matches:false};},
    Option:class{constructor(label,value){this.value=value;}},
    CustomEvent:class{constructor(name,options){this.type=name;this.detail=options?.detail;}}});
  assert.match(elements.topbar.innerHTML,/class="tm-brand__mark" aria-hidden="true">V/);
  assert.match(elements.topbar.innerHTML,/class="tm-segmented tm-segmented--sm/);
  assert.match(elements.rail.innerHTML,/class="tm-nav__item"/);
  assert.equal(theme,'dark');
  assert.equal(radios[1].checked,true);
  elements.themes.change({target:{value:'coffee'}});
  assert.equal(theme,'coffee');assert.equal(saved,'coffee');assert.equal(notification,'coffee');
  {
    assert.match(elements.rail.innerHTML,/data-visualis-settings/);
    assert.match(elements.topbar.innerHTML,/data-visualis-settings/);
    assert.equal(document.documentElement.dataset.visualisTimeZone,mode==='gallery'?'Europe/Warsaw':'UTC');
    assert.ok(timeZone.options.some(option=>option.value==='Europe/Warsaw'));
    trigger.click();
    assert.ok(dialog.open);
    timeZone.value='Europe/Warsaw';
    timeZone.change();
    assert.equal(document.documentElement.dataset.visualisTimeZone,'Europe/Warsaw');
    assert.equal(saved,'Europe/Warsaw');
    assert.equal(event,'visualis:timezonechange');
  }
  if(mode==='live'){
    assert.match(elements.topbar.innerHTML,/id="range"[^>]*aria-label="Chart time window"/);
    assert.match(elements.rail.innerHTML,/data-view="dashboard"/);
    assert.match(elements.rail.innerHTML,/id="nav-sessions"/);
    assert.ok(elements.rail.innerHTML.indexOf('nav-sessions')<elements.rail.innerHTML.indexOf('nav-experiments'));
    assert.match(elements.rail.innerHTML,/id="nav-experiments"/);
    assert.match(elements.rail.innerHTML,/id="nav-sources"/);
    assert.doesNotMatch(elements.topbar.innerHTML,/conjectures/);
  }
  if(mode!=='live')assert.doesNotMatch(elements.topbar.innerHTML,/id="range"/);
}
for(const file of ['web/live/index.html','web/gallery/index.html']){
  const html=readFileSync(file,'utf8');
  for(const name of ['tm-shell','tm-topbar','tm-sidebar','tm-main','assets/shell.js','assets/favicon.svg'])assert.ok(html.includes(name),file+': '+name);
}
console.log('PASS: shared branding, navigation, theme persistence and notification');
