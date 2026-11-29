// Jarvis HUD: a status pill that follows the same "jarvis" events as the main window.
const $ = (selector) => document.querySelector(selector);
const native = !!window.__TAURI__;
const invoke = native ? window.__TAURI__.core.invoke : async () => null;

const SUBTITLE_SECONDS = 9;
const ERROR_SECONDS = 7;
const tools = {
  web_search: 'шукаю в інтернеті', pc_ui_read: 'читаю вікно', pc_ui_act: 'дію в програмі',
  pc_system_status: 'перевіряю ПК', pc_media: 'керую звуком', timer_start: 'ставлю таймер',
  background_start: 'запускаю у фоні', browser_open: 'відкриваю сайт', browser_read: 'читаю сторінку',
  browser_click: 'натискаю на сторінці', browser_fill: 'заповнюю поле', pc_open_url: 'відкриваю сайт',
  pc_open_app: 'відкриваю програму', pc_open_installed_app: 'відкриваю програму',
  pc_screenshot: 'дивлюся на екран', pc_click: 'натискаю', pc_type_text: 'вводжу текст',
  pc_hotkey: 'натискаю клавіші', reminder_add: 'ставлю нагадування', memory_learn: 'запам’ятовую',
  memory_save: 'запам’ятовую', note_save: 'записую нотатку', diary_read: 'читаю щоденник',
  desk_open_app: 'працюю на своєму столі', desk_ui_act: 'працюю на своєму столі',
};

const state = {
  listening: false, busy: false, phase: 'idle', mic: '', tool: '', voiceReady: true,
  heard: '', answer: '', live: '', error: '', tasks: 0,
  shownAt: 0, errorAt: 0, expanded: null,
};

// About 3 lines at 13px in a 372px pill: the newest words stay visible while it streams.
function tail(text, max = 135) {
  const clean = text.replace(/[*#`]/g, '').replace(/\s+/g, ' ').trim();
  return clean.length > max ? '…' + clean.slice(clean.length - max) : clean;
}

function label() {
  const now = Date.now();
  if (state.error && now - state.errorAt < ERROR_SECONDS * 1000) return ['error', 'Помилка'];
  if (state.phase === 'playing') return ['speaking', 'Говорю'];
  if (state.busy) return ['thinking', state.tool ? `Виконую: ${state.tool}` : 'Думаю…'];
  if (state.phase === 'preparing') return ['thinking', 'Готую голос…'];
  if (state.listening && /Розпізнаю/.test(state.mic)) return ['hearing', 'Розпізнаю…'];
  if (!state.voiceReady) return ['off', 'Голос не підключено · VoiceStudio'];
  if (state.listening) return [/команду|продовження/.test(state.mic) ? 'hearing' : 'listening', state.mic || 'Слухаю «Джарвіс»'];
  return ['off', 'Мікрофон вимкнено'];
}

function render() {
  const now = Date.now();
  const [mode, text] = label();
  const hud = $('#hud');
  hud.dataset.state = mode;
  hud.dataset.voice = state.voiceReady ? 'ready' : 'offline';
  $('#hud-label').textContent = text;
  $('#hud-label').title = text;

  const recent = now - state.shownAt < SUBTITLE_SECONDS * 1000;
  const answer = state.error && mode === 'error' ? state.error : (state.live || state.answer);
  const showText = mode === 'error' || state.busy || state.phase !== 'idle' || recent;
  $('#hud-heard').hidden = !(showText && state.heard);
  $('#hud-heard').textContent = state.heard ? `«${tail(state.heard, 90)}»` : '';
  $('#hud-answer').hidden = !(showText && answer);
  $('#hud-answer').textContent = answer ? tail(answer) : '';
  const expanded = showText && !!(state.heard || answer);
  hud.dataset.expanded = String(expanded);
  if (expanded !== state.expanded) {
    state.expanded = expanded;
    invoke('hud_layout', { expanded }).catch(() => {});
  }

  $('#hud-stop').hidden = !(state.busy || state.phase !== 'idle');
  $('#hud-tasks').hidden = state.tasks === 0;
  $('#hud-tasks').textContent = `У фоні: ${state.tasks}`;
  $('#hud-tasks').title = `Фонових задач працює: ${state.tasks}`;
}

function touch() { state.shownAt = Date.now(); }

function onEvent({ payload: { kind, data } }) {
  switch (kind) {
    case 'listening': state.listening = !!data; break;
    case 'mic_status': state.mic = String(data || ''); break;
    case 'busy':
      state.busy = !!data;
      if (data) { state.tool = ''; state.live = ''; state.answer = ''; state.error = ''; }
      touch(); break;
    case 'activity': state.tool = tools[data] || ''; break;
    case 'narration': if (data?.text) state.tool = String(data.text).replace(/\.$/, '').toLowerCase(); break;
    case 'heard': state.heard = String(data || ''); state.live = ''; state.answer = ''; touch(); break;
    case 'delta': state.live += data || ''; touch(); break;
    case 'message':
      if (data?.role === 'user') { state.heard = data.text; state.answer = ''; state.live = ''; }
      else if (data?.role === 'assistant') { state.answer = data.text; state.live = ''; }
      touch(); break;
    case 'reminder': state.heard = ''; state.answer = `Нагадую: ${data?.text || ''}`; touch(); break;
    case 'voice_phase': state.phase = data || 'idle'; if (data === 'idle') touch(); break;
    case 'voice_ready': state.voiceReady = !!data; break;
    case 'voice_ok': state.voiceReady = true; break;
    case 'error': state.error = String(data || ''); state.errorAt = Date.now(); touch(); break;
    case 'tasks': state.tasks = (data || []).filter(t => t.status === 'running').length; break;
    default: return;
  }
  render();
}

$('#hud-orb').addEventListener('click', () => invoke('show_main').catch(() => {}));
$('#hud-stop').addEventListener('click', () => invoke('stop_action').catch(() => {}));
// Collapse the subtitles once they are old.
setInterval(render, 1000);

if (native) {
  const snapshot = await invoke('bootstrap').catch(() => null);
  if (snapshot) {
    state.listening = !!snapshot.listening;
    state.busy = !!snapshot.busy;
    state.phase = snapshot.voice_phase || 'idle';
    state.voiceReady = !!snapshot.voice_ready;
    state.tasks = (snapshot.tasks || []).filter(t => t.status === 'running').length;
  }
  await window.__TAURI__.event.listen('jarvis', onEvent);
  render();
} else {
  // Browser preview: walk through the real states with sample content.
  $('#hud-preview').hidden = false;
  document.body.style.background = '#2a2c33';
  document.body.style.padding = '16px';
  $('#hud').style.width = '372px';
  const emit = (kind, data) => onEvent({ payload: { kind, data } });
  const script = [
    () => emit('listening', true),
    () => emit('mic_status', 'Розпізнаю локально…'),
    () => { emit('heard', 'Перевір стан мого ноутбука і скажи, що найбільше навантажує процесор'); emit('busy', true); },
    () => emit('activity', 'pc_system_status'),
    () => { emit('voice_phase', 'playing'); for (const w of 'Процесор завантажений на 26%, оперативна пам’ять — на 80%: це вже доволі багато. Найбільше навантажує Chrome — 10%.'.split(/(?<= )/)) emit('delta', w); },
    () => { emit('busy', false); emit('message', { role: 'assistant', text: 'Процесор завантажений на 26%, оперативна пам’ять — на 80%: це вже доволі багато. Найбільше навантажує Chrome — 10%.' }); emit('tasks', [{ status: 'running' }, { status: 'running' }]); },
    () => { emit('voice_phase', 'idle'); emit('mic_status', 'Слухаю продовження…'); },
    () => emit('error', 'Codex не відповів на turn/start. Повторіть підключення.'),
    () => { emit('mic_status', 'Слухаю «Джарвіс»'); state.shownAt = 0; state.errorAt = 0; emit('tasks', []); },
    () => emit('listening', false),
  ];
  let step = 0;
  const params = new URLSearchParams(location.search);
  if (params.has('step')) {
    for (let i = 0; i <= Number(params.get('step')); i++) script[i]?.();
  } else {
    setInterval(() => { script[step % script.length](); step++; }, 1800);
  }
  render();
}
