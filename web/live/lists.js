// Shared by the Sessions and Experiments views, including the public replay.
const byId=id=>document.getElementById(id);
function element(tag,cls,text=''){
  const node=document.createElement(tag);
  node.className=cls;
  node.textContent=text;
  return node;
}

// A continuation is one visible row. Keep its earlier labels discoverable,
// while edits still apply to the individual record that owns each label.
export function recordTags(item){
  const labels=[...(item.session_tags||[]),...(item.parts||[item]).flatMap(run=>run.tags||[])];
  return [...new Set(labels)].sort();
}

export function filterRecords(rows,{query,status,tag},stateOf,fieldsOf){
  const terms=query.trim().toLowerCase().replace(/(^|\s)tag:\s+/g,'$1tag:').split(/\s+/).filter(Boolean);
  const labels=terms.filter(t=>t.startsWith('tag:')).map(t=>t.slice(4));
  const words=terms.filter(t=>!t.startsWith('tag:'));
  if(tag)labels.push(tag);
  return rows.filter(row=>{
    if(status&&status!==stateOf(row))return false;
    if(!terms.length&&!tag)return true;
    const tags=recordTags(row);
    if(!labels.every(label=>tags.includes(label)))return false;
    if(!words.length)return true;
    const text=[stateOf(row),...tags,...fieldsOf(row)].join(' ').toLowerCase();
    return words.every(word=>text.includes(word));
  });
}

// Keep a selected filter if its last record disappears during a live refresh.
function fillOptions(select,values){
  const selected=select.value;
  if(selected)values.add(selected);
  const options=[...values].sort();
  if(select.options.length===options.length+1&&options.every((v,i)=>select.options[i+1].value===v))return;
  select.replaceChildren(select.options[0],...options.map(value=>new Option(value,value)));
  select.value=selected;
}

export function createList(kind,changed,saveTag){
  const get=key=>byId(kind+'-'+key);
  const search=get('search'),status=get('status'),tag=get('tag'),reset=get('reset');
  const headers=[...get('table-wrap').querySelectorAll('thead th')];
  const body=get('list');
  search.oninput=status.onchange=tag.onchange=changed;
  reset.onclick=()=>{
    search.value=status.value=tag.value='';
    changed();
    search.focus();
  };
  function filter(rows,stateOf,fieldsOf){
    fillOptions(status,new Set(rows.map(stateOf)));
    fillOptions(tag,new Set(rows.flatMap(recordTags)));
    const filters={query:search.value.trim(),status:status.value,tag:tag.value};
    reset.hidden=!(filters.query||filters.status||filters.tag);
    return filterRecords(rows,filters,stateOf,fieldsOf);
  }
  function show(rows,matched,total){
    // The compact mobile layout labels cells using the visible table headers.
    const labels=headers.filter(h=>!h.hidden).map(h=>h.dataset.label);
    for(const row of rows){
      Array.from(row.cells).forEach((cell,i)=>{cell.dataset.label=labels[i];});
    }
    const active=body.contains(document.activeElement)?document.activeElement:null;
    const key=active?.closest('tr')?.dataset.id;
    const index=key?Array.from(active.closest('tr').querySelectorAll('a,button')).indexOf(active):-1;
    body.replaceChildren(...rows);
    if(index>=0)rows.find(r=>r.dataset.id===key)?.querySelectorAll('a,button')[index]?.focus({preventScroll:true});
    get('table-wrap').hidden=!matched;
    const count=(matched===total?rows.length:matched)+' of '+total;
    get('count').title=matched===total?'On this page / total':'Matching / total';
    if(get('count').textContent!==count)get('count').textContent=count;
  }
  function tagCell(item){
    const cell=element('td',''),group=element('div','visualis-tags');
    const tags=recordTags(item);
    for(const label of tags){
      const chip=element('button','tm-chip tm-chip--toggle',label);
      chip.type='button';
      chip.title='Filter by tag '+label;
      chip.setAttribute('aria-pressed',String(tag.value===label));
      chip.onclick=()=>{tag.value=tag.value===label?'':label;changed();};
      group.append(chip);
    }
    const edit=element('button','tm-btn tm-btn--ghost tm-btn--sm',tags.length?'+':'+ Tag');
    edit.type='button';
    edit.title='Edit tags';
    edit.setAttribute('aria-label','Edit tags for '+item.title);
    edit.setAttribute('aria-haspopup','dialog');
    edit.dataset.editTags=item.id;
    edit.onclick=()=>editTags(kind,item,saveTag,()=>{
      const target=Array.from(body.querySelectorAll('[data-edit-tags]')).find(b=>b.dataset.editTags===item.id);
      (target||search).focus({preventScroll:true});
    });
    group.append(edit);
    cell.append(group);
    return cell;
  }
  return {filter,show,tagCell};
}

function editTags(kind,item,saveTag,restoreFocus){
  const dialog=byId('tag-editor'),input=byId('tag-name'),form=byId('tag-form');
  const error=byId('tag-error'),inherited=byId('tag-inherited');
  const records=[item,...(item.parts?.slice(0,-1)||[])].map(run=>({id:run.id,tags:run.tags||[]}));
  byId('tag-title').textContent=kind==='session'?'Session tags':'Experiment tags';
  byId('tag-record').textContent=item.title;
  inherited.hidden=!item.session_tags?.length;
  inherited.textContent=inherited.hidden?'':'Session tags · '+item.session_tags.join(', ')+'. Edit these in Sessions.';
  error.textContent=input.value='';
  let busy=false;
  async function change(record,tag,method){
    if(busy)return;
    if(!/^[a-z0-9_-]{1,32}$/.test(tag)){error.textContent=byId('tag-hint').textContent;return;}
    busy=true;
    error.textContent='';
    for(const button of dialog.querySelectorAll('button'))button.disabled=true;
    input.readOnly=true;
    try{
      record.tags=await saveTag(kind,record.id,tag,method);
      if(method==='PUT')input.value='';
      render();
    }catch(e){error.textContent=e.message;}
    finally{
      busy=false;
      for(const button of dialog.querySelectorAll('button'))button.disabled=false;
      input.readOnly=false;
      input.focus();
    }
  }
  function render(){
    const list=byId('tag-list');
    list.replaceChildren();
    for(const record of records){
      for(const tag of record.tags){
        const label=record.id===item.id?tag:record.id+' · '+tag;
        const chip=element('span','tm-chip',label);
        const remove=element('button','tm-chip__remove','×');
        remove.type='button';
        remove.setAttribute('aria-label','Remove tag '+label);
        remove.onclick=()=>change(record,tag,'DELETE');
        chip.append(remove);
        list.append(chip);
      }
    }
  }
  render();
  form.onsubmit=event=>{event.preventDefault();change(records[0],input.value.trim().toLowerCase(),'PUT');};
  dialog.onclick=event=>{if(event.target===dialog&&!busy)dialog.close();};
  dialog.oncancel=event=>{if(busy)event.preventDefault();};
  dialog.onclose=restoreFocus;
  dialog.showModal();
}

// Move the actual panel so a zoomed search keeps the current query, selection,
// sort and pagination. All live refreshes still address the same elements.
export function setupPanelZoom(iconAction,resize){
  const dialog=byId('panel-zoom'),back=byId('back-sessions');
  const expand='M2 6V2h4M10 2h4v4M14 10v4h-4M6 14H2v-4';
  const collapse='M2 6h4V2M14 6h-4V2M10 14v-4h4M6 14v-4H2';
  const buttons=new Map();
  let slot;
  function setExpanded(panel,expanded){
    const button=buttons.get(panel);
    button.title=expanded?'Collapse panel':'Expand panel';
    button.setAttribute('aria-label',button.title);
    button.setAttribute('aria-expanded',String(expanded));
    button.querySelector('path').setAttribute('d',expanded?collapse:expand);
  }
  function restore(){
    const current=dialog.firstElementChild;
    if(!current)return;
    setExpanded(current,false);
    slot.replaceWith(current);
    back.hidden=true;
    return current;
  }
  function show(id){
    const panel=byId(id);
    restore();
    slot=element('div','');
    slot.setAttribute('aria-hidden','true');
    slot.style.height=panel.getBoundingClientRect().height+'px';
    panel.replaceWith(slot);
    dialog.append(panel);
    dialog.setAttribute('aria-labelledby',panel.getAttribute('aria-labelledby'));
    back.hidden=id!=='session-detail-panel';
    setExpanded(panel,true);
    if(!dialog.open)dialog.showModal();
    dialog.scrollTop=0;
    buttons.get(panel).focus({preventScroll:true});
    requestAnimationFrame(resize);
  }
  for(const id of ['session-panel','experiment-panel','session-detail-panel']){
    const panel=byId(id);
    const button=iconAction('Expand panel',()=>dialog.open?dialog.close():show(id),expand);
    button.classList.add('visualis-expand');
    button.setAttribute('aria-controls',dialog.id);
    button.setAttribute('aria-expanded','false');
    panel.querySelector('header').append(button);
    buttons.set(panel,button);
  }
  back.onclick=()=>show('session-panel');
  dialog.onclick=event=>{if(event.target===dialog)dialog.close();};
  dialog.onclose=()=>{
    const panel=restore();
    if(panel)buttons.get(panel).focus({preventScroll:true});
    requestAnimationFrame(resize);
  };
  return {show};
}
