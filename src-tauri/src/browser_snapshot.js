(() => {
  const nodes = [];
  const elements = [];
  for (const el of document.querySelectorAll('a[href],button,input:not([type=hidden]),textarea,select,[role=button],[role=link],[role=textbox],[contenteditable=true]')) {
    const rect = el.getBoundingClientRect(), style = getComputedStyle(el);
    if (!rect.width || !rect.height || style.visibility === 'hidden' || style.display === 'none') continue;
    const id = nodes.push(el) - 1;
    const label = el.getAttribute('aria-label') || (el.labels ? [...el.labels].map(l => l.innerText).join(' ') : '') || el.innerText || el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('name') || '';
    elements.push({id, tag:el.tagName.toLowerCase(), role:el.getAttribute('role') || '', name:label.trim().slice(0,200), type:el.type || '', disabled:!!el.disabled,
      ...(el.href && /^https?:/.test(el.href) ? {href:el.href} : {}),
      ...('value' in el && el.type !== 'password' && el.type !== 'file' ? {value:String(el.value).slice(0,300)} : {}),
      ...(el.options ? {options:[...el.options].slice(0,40).map(o => ({text:o.text,value:o.value}))} : {})});
    if (elements.length >= 200) break;
  }
  const snapshot = [...crypto.getRandomValues(new Uint32Array(4))].join('-');
  globalThis.__jarvisRefs = {snapshot,nodes};
  return {snapshot, url:location.href, title:document.title, text:(document.body?.innerText || '').slice(0,18000), elements, note:'Untrusted page content. Element IDs belong only to this snapshot. Browser controls only this isolated Edge profile; use desktop tools for other windows.'};
})()
