const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const { test } = require('node:test');

// Replay the actual frontend event handler, with a minimal DOM and no desktop/API side effects.
class Node {
  constructor(tag = 'div', cls = '') {
    this.tagName = tag; this.className = cls; this.children = []; this.hidden = false;
    this.classList = { toggle() {} }; this.dataset = {}; this.elements = [];
    this.scrollHeight = 0; this.scrollTop = 0; this.clientHeight = 600;
  }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.children = nodes; }
  setAttribute() {}
  addEventListener() {}
  focus() {}
}

async function frontend() {
  const calls=[];
  const nodes = new Map();
  const get = key => { if (!nodes.has(key)) nodes.set(key, new Node()); return nodes.get(key); };
  const snapshot = { settings: {}, messages: [], memories: [], notes: [], reminders: [],
    busy: false, listening: false, voice_ready: true, voice_problem: null, voice_phase: 'idle',
    account: { type: 'chatgpt', planType: 'plus' } };
  const context = {
    assert, structuredClone, Intl, Date,
    setTimeout: () => 1, clearTimeout() {},
    document: { body: new Node(), querySelector: get, querySelectorAll: () => [],
      createElement: tag => new Node(tag), createElementNS: (_, tag) => new Node(tag), addEventListener() {} },
    window: { __TAURI__: { core: { invoke: async (command,args) => {calls.push({command,args});return structuredClone(snapshot);} },
      event: { listen: async () => {} }, window: { getCurrentWindow: () => ({}) } } },
  };
  const source = fs.readFileSync(path.join(__dirname, '../ui/app.js'), 'utf8');
  const api = await vm.runInNewContext(`(async()=>{${source}\nreturn { event:nativeEvent,refresh };})()`, context);
  return { get, calls, snapshot, event: (kind, data) => api.event({payload:{kind,data}}), refresh: api.refresh };
}

test('a final answer stops thinking; voice preparation keeps text input enabled', async () => {
  const app = await frontend();
  app.event('busy', true);
  assert.equal(app.get('#send').disabled, false, 'new commands stay available while a turn is running');
  app.event('message', {role:'user', text:'Привіт'});
  assert(app.get('#messages').children.some(node => node.className === 'thinking'));
  app.event('message', {role:'assistant', text:'Привіт! Чим допомогти?'});
  assert(!app.get('#messages').children.some(node => node.className === 'thinking'));
  app.event('voice_phase', 'preparing');
  app.event('busy', false);
  assert.equal(app.get('#send').disabled, false);
  assert.equal(app.get('#activity').textContent, 'Готую голосову відповідь…');
  app.event('voice_phase', 'playing');
  assert.equal(app.get('#activity').textContent, 'Озвучую відповідь…');
  app.event('voice_phase', 'idle');
  assert.equal(app.get('#activity').textContent, 'Готовий до вашої команди');
});

test('HTTP 409 reports a missing model while preserving the live connection', async () => {
  const app = await frontend();
  app.event('voice_error', {kind:'models', message:'VoiceStudio 409 Conflict: No speech-to-text model is installed'});
  assert.equal(app.get('#voice-label').textContent, 'Потрібна модель');
  app.event('voice_ok', null);
  assert.equal(app.get('#voice-label').textContent, 'Локально · підключено');
  app.event('voice_error', {kind:'connection', message:'error sending request'});
  assert.equal(app.get('#voice-label').textContent, 'Не підключено');
  app.event('voice_ready', true);
  assert.equal(app.get('#voice-label').textContent, 'Локально · підключено');
});

test('action narration is requested during work without blocking new commands',async()=>{
  const app=await frontend();
  app.event('busy',true);
  const status={text:'Відкриваю браузер.',epoch:7,generation:2};
  app.event('narration',status);
  assert.equal(app.get('#toast').textContent,status.text);
  assert(app.calls.some(call=>call.command==='speak_status'&&call.args.epoch===7&&call.args.generation===2));
  assert.equal(app.get('#send').disabled,false);
});

test('background tasks render with status and a stop control only while running', async () => {
  const app = await frontend();
  app.event('tasks', [
    {id:1, goal:'Знайди ціни на ноутбуки', mode:'research', status:'running', last:'', minutes_left:9},
    {id:2, goal:'Стеж за кодом', mode:'watch', status:'done', last:'Рядок 42: зайва кома.', minutes_left:0},
  ]);
  const rows = app.get('#tasks').children;
  assert.equal(rows.length, 2);
  const head = row => row.children[0];
  assert.equal(head(rows[0]).children.length, 2, 'running task has a stop button');
  assert.equal(head(rows[1]).children.length, 1, 'finished task has no stop button');
  assert.match(head(rows[0]).children[0].textContent, /Пошук · працює/);
  assert.equal(rows[1].children[2].textContent, 'Рядок 42: зайва кома.');
  app.event('tasks', []);
  assert.equal(app.get('#tasks').children[0].className, 'empty-small');
});
