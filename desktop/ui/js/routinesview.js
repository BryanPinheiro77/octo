import { activeDevice } from './device.js';
import { closeDialog, confirm, openDialog } from './dialogs.js';
import { $, h, svg } from './dom.js';
import { pickFolder } from './folders.js';
import { kindColor, label } from './format.js';
import { hubText, t } from './i18n.js';
import { ICON_FOLDER, ICON_PLUS } from './icons.js';
import {
  MAX_EVERY_HOURS, MAX_ROUTINES, MAX_ROUTINE_FOLDER, MAX_ROUTINE_HISTORY, MAX_ROUTINE_INSTRUCTION, MAX_ROUTINE_NAME, MISSED_POLICIES, SCHEDULE_KINDS, WEEK_ORDER,
  deleteRoutineMessage, emptyForm, formOf, lastResultText, nextRunText, resultText, resultTone, routineAgents, routinesOf, runRoutineMessage, saveRoutineMessage, scheduleText,
  toggleRoutineMessage, updateRoutineMessage, validateForm, weekdayName, whenText,
} from './routines.js';
import { toggle } from './settings.js';
import { currentWhere, findAgent, state } from './state.js';
import { send } from './transport.js';

const expanded = new Set();
const TONES = { good: 't-green', bad: 't-red', busy: 't-working', quiet: 't-faint' };

export const routinesSignature = () => JSON.stringify([routinesOf(state.overview), state.overview ? state.overview.kinds : null, Boolean(activeDevice())]);

const now = () => Date.now() - state.skew;

function pickedFolder(form, reopen) {
  pickFolder(form.folder || currentWhere(), (path) => { form.folder = path; });
  $('dialog').addEventListener('close', reopen, { once: true });
}

function field(caption, control, hint) {
  return h('label', { class: 'routine-field' }, h('span', { class: 'caps' }, caption), control, hint ? h('span', { class: 'setting-description' }, hint) : null);
}

function textInput(form, key, props = {}) {
  return h('input', { class: 'field', type: 'text', spellcheck: 'false', value: form[key], 'data-field': key, oninput: (event) => { form[key] = event.target.value; }, ...props });
}

function dayButtons(form, redraw) {
  return h(
    'div',
    { class: 'routine-days', role: 'group', 'aria-label': t('Days of the week'), 'data-field': 'days' },
    ...WEEK_ORDER.map((day) =>
      h('button', {
        class: 'routine-day',
        type: 'button',
        'aria-pressed': String(form.days.includes(day)),
        onclick: () => {
          form.days = form.days.includes(day) ? form.days.filter((chosen) => chosen !== day) : [...form.days, day];
          redraw();
        },
      }, weekdayName(day)),
    ),
  );
}

function scheduleControls(form, redraw) {
  const kinds = { daily: t('Every day'), weekdays: t('Days of the week'), every: t('Every few hours') };
  const kindButtons = h(
    'div',
    { class: 'segmented', role: 'group', 'aria-label': t('Schedule') },
    ...SCHEDULE_KINDS.map((kind) => h('button', { type: 'button', 'aria-pressed': String(form.kind === kind), onclick: () => { form.kind = kind; redraw(); } }, kinds[kind])),
  );
  const time = h('input', { class: 'field routine-time', type: 'time', value: form.time, 'data-field': 'time', 'aria-label': t('Time of day'), oninput: (event) => { form.time = event.target.value; } });
  const hours = h('input', {
    class: 'field routine-hours', type: 'number', min: '1', max: String(MAX_EVERY_HOURS), value: String(form.hours), 'data-field': 'hours', 'aria-label': t('Hours between runs'), oninput: (event) => { form.hours = event.target.value; },
  });
  const body = form.kind === 'every'
    ? h('div', { class: 'routine-line' }, h('span', { class: 't-muted' }, t('Every')), hours, h('span', { class: 't-muted' }, t('hours')))
    : h('div', { class: 'routine-line' }, form.kind === 'weekdays' ? dayButtons(form, redraw) : null, h('span', { class: 't-muted' }, t('at')), time);
  return h('div', { class: 'routine-schedule' }, kindButtons, body);
}

function missedControls(form, redraw) {
  const texts = { skip: t('Skip it'), runOnOpen: t('Run when Octo opens') };
  return h(
    'div',
    { class: 'segmented', role: 'group', 'aria-label': t('If the computer was off') },
    ...MISSED_POLICIES.map((policy) => h('button', { type: 'button', 'aria-pressed': String(form.missed === policy), onclick: () => { form.missed = policy; redraw(); } }, texts[policy])),
  );
}

function openEditor(routine) {
  const routines = routinesOf(state.overview);
  const agents = routineAgents(state.overview && state.overview.kinds);
  const form = routine ? formOf(routine) : emptyForm((agents[0] || [''])[0], currentWhere());
  const editing = routine ? routine.id : null;
  const problem = h('p', { class: 'routine-problem', role: 'alert' });
  const draw = () => {
    const redraw = () => draw();
    const options = !form.agent || agents.some(([kind]) => kind === form.agent) ? agents : [[form.agent, label(form.agent)], ...agents];
    const select = h(
      'select',
      { class: 'field', 'data-field': 'agent', 'aria-label': t('Agent'), onchange: (event) => { form.agent = event.target.value; } },
      ...options.map(([kind, name]) => h('option', { value: kind, selected: kind === form.agent }, name)),
    );
    const folder = h(
      'div',
      { class: 'routine-folder' },
      textInput(form, 'folder', { maxlength: String(MAX_ROUTINE_FOLDER), placeholder: t('Project folder') }),
      h('button', { class: 'button', type: 'button', onclick: () => pickedFolder(form, draw) }, svg(ICON_FOLDER), h('span', null, t('Choose…'))),
    );
    const instruction = h('textarea', {
      class: 'field routine-instruction', 'data-field': 'instruction', spellcheck: 'false', maxlength: String(MAX_ROUTINE_INSTRUCTION), placeholder: t('What should the agent do on each run?'),
      oninput: (event) => { form.instruction = event.target.value; },
    }, form.instruction);
    const save = () => {
      const found = validateForm(form, routines, editing);
      problem.textContent = found ? found.message : '';
      if (found) {
        $('dialog').querySelector(`[data-field="${found.field}"]`)?.focus();
        return;
      }
      send(routine ? updateRoutineMessage(editing, form) : saveRoutineMessage(form));
      closeDialog();
    };
    openDialog(
      routine ? t('Edit the routine {name}', { name: routine.name }) : t('New routine'),
      h(
        'div',
        { class: 'routine-form' },
        field(t('Name'), textInput(form, 'name', { maxlength: String(MAX_ROUTINE_NAME), placeholder: t('Nightly dependency update') })),
        h('div', { class: 'routine-pair' }, field(t('Agent'), select), field(t('Project folder'), folder)),
        field(t('Instruction'), instruction, t('The agent gets this as its task, in a new worktree of the project.')),
        field(t('Runs'), scheduleControls(form, redraw)),
        field(t('If the computer was off'), missedControls(form, redraw), form.missed === 'runOnOpen' ? t('A missed run starts once when Octo opens.') : t('A missed run is skipped and the next one is scheduled.')),
        problem,
      ),
      [h('button', { class: 'button', type: 'button', onclick: closeDialog }, t('Cancel')), h('button', { class: 'button primary', type: 'button', onclick: save }, t('Save'))],
    );
  };
  draw();
}

async function deleteRoutine(routine) {
  const sure = await confirm({ title: t('Delete the routine {name}?', { name: routine.name }), text: t('It stops running. The agents it already started are not touched.'), action: t('Delete'), danger: true });
  if (sure) send(deleteRoutineMessage(routine.id));
}

function historyRows(routine, openAgent, redraw) {
  const runs = routine.history.slice(0, MAX_ROUTINE_HISTORY);
  if (!runs.length) return h('p', { class: 'routine-empty' }, t('Never ran'));
  return h(
    'ul',
    { class: 'routine-history' },
    ...runs.map((run) => {
      const agent = run.agent === null || run.agent === undefined ? null : findAgent(run.agent);
      const link = run.agent === null || run.agent === undefined
        ? h('span', { class: 't-faint' }, '—')
        : agent
          ? h('button', { class: 'link-button', type: 'button', onclick: () => openAgent(agent) }, `#${run.agent}`)
          : h('span', { class: 't-faint' }, `#${run.agent}`);
      return h(
        'li',
        null,
        h('span', { class: 'routine-when' }, whenText(run.at, now())),
        link,
        h('span', { class: TONES[resultTone(run.result)] }, resultText(run.result)),
        run.note ? h('span', { class: 't-faint routine-note' }, hubText(run.note)) : null,
      );
    }),
  );
}

function routineRow(routine, openAgent, redraw, editable) {
  const open = expanded.has(routine.id);
  const run = routine.history[0];
  const last = h('span', { class: run ? TONES[resultTone(run.result)] : 't-faint' }, lastResultText(routine, now()));
  const actions = editable
    ? h(
      'div',
      { class: 'setting-controls' },
      toggle(routine.enabled, (on) => send(toggleRoutineMessage(routine.id, on)), t('Enabled')),
      h('button', { class: 'link-button', type: 'button', onclick: () => send(runRoutineMessage(routine.id)) }, t('Run now')),
      h('button', { class: 'link-button', type: 'button', onclick: () => openEditor(routine) }, t('Edit')),
      h('button', { class: 'link-button', type: 'button', onclick: () => deleteRoutine(routine) }, t('Delete')),
    )
    : null;
  return h(
    'div',
    { class: 'routine', 'data-routine': String(routine.id) },
    h(
      'div',
      { class: 'setting' },
      h(
        'div',
        { class: 'setting-text' },
        h('span', { class: 'setting-title' }, routine.name, ' ', h('span', { class: 'routine-agent', style: `color:${kindColor(routine.agent)}` }, label(routine.agent))),
        h('span', { class: 'setting-description' }, `${scheduleText(routine.schedule)} · ${t('Next')}: ${nextRunText(routine, now())}`),
        h('span', { class: 'setting-description routine-last' }, t('Last'), ': ', last),
        h('span', { class: 'setting-description mono-inline routine-folder-text' }, routine.folder),
      ),
      actions,
    ),
    h('button', { class: 'link-button routine-history-toggle', type: 'button', 'aria-expanded': String(open), onclick: () => { if (open) expanded.delete(routine.id); else expanded.add(routine.id); redraw(); } }, open ? t('Hide history') : t('Show history')),
    open ? historyRows(routine, openAgent, redraw) : null,
  );
}

export function routinesSection(openAgent, redraw) {
  const routines = routinesOf(state.overview);
  const editable = !activeDevice();
  const agents = routineAgents(state.overview && state.overview.kinds);
  const full = routines.length >= MAX_ROUTINES;
  const add = h(
    'button',
    { class: 'button primary routine-new', type: 'button', disabled: !editable || full || !agents.length, onclick: () => openEditor(null) },
    svg(ICON_PLUS),
    h('span', null, t('New routine')),
  );
  return h(
    'section',
    { class: 'settings-section' },
    h(
      'div',
      { class: 'settings-heading with-text' },
      h('h2', null, t('Routines')),
      h('p', null, t('An agent starts on a schedule in a new worktree of a project and runs its tests when it finishes. Octo only calls you when a run fails.')),
    ),
    h('div', { class: 'routine-bar' }, add, h('span', { class: 'setting-description' }, t('{count} of {max} routines', { count: routines.length, max: MAX_ROUTINES }))),
    editable ? null : h('p', { class: 'routine-empty' }, t('Routines belong to each computer. Switch back to this computer to change them.')),
    routines.length ? routines.map((routine) => routineRow(routine, openAgent, redraw, editable)) : h('p', { class: 'routine-empty' }, t('No routines yet.')),
  );
}
